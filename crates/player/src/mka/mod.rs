//! Matroska audio for the player (#1026).
//!
//! The Matroska reader is not among the format readers of rodio's decoder
//! (#956). That decoder tells a format by content, and would give the reader
//! any file that holds Matroska data, whatever its type. A file that starts
//! with an EBML header comes here instead: it passes [`check::check`] first,
//! then the reader reads it. Its first audio track decodes through the codecs
//! of the decoder, or through the Opus decoder of this crate.

mod check;

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use symphonia::core::audio::{Channels, SampleBuffer, SignalSpec};
use symphonia::core::codecs::{
    CodecType, Decoder, DecoderOptions, CODEC_TYPE_NULL, CODEC_TYPE_OPUS, CODEC_TYPE_PCM_F32LE,
    CODEC_TYPE_PCM_F64LE, CODEC_TYPE_PCM_S16BE, CODEC_TYPE_PCM_S16LE, CODEC_TYPE_PCM_S24BE,
    CODEC_TYPE_PCM_S24LE, CODEC_TYPE_PCM_S32BE, CODEC_TYPE_PCM_S32LE,
};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::units::TimeBase;
use symphonia_format_mkv::MkvReader;

use crate::opus;

/// The PCM codecs of Matroska.
const PCM: [CodecType; 8] = [
    CODEC_TYPE_PCM_S16LE,
    CODEC_TYPE_PCM_S16BE,
    CODEC_TYPE_PCM_S24LE,
    CODEC_TYPE_PCM_S24BE,
    CODEC_TYPE_PCM_S32LE,
    CODEC_TYPE_PCM_S32BE,
    CODEC_TYPE_PCM_F32LE,
    CODEC_TYPE_PCM_F64LE,
];
/// The most PCM frames in one block that the player takes: about 22 seconds
/// at 48 kHz. The decoder holds room for that many.
const MAX_PCM_FRAMES: u64 = 1 << 20;

/// Whether the file at `path` starts with an EBML header.
pub(crate) fn is_matroska(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && magic == [0x1A, 0x45, 0xDF, 0xA3]
}

/// The file at `path`, checked, in the Matroska reader, with what the check
/// found that the reader does not read.
fn reader(path: &Path) -> Result<(MkvReader, check::Checked), String> {
    let checked = check::check(path)?;
    let file = File::open(path).map_err(|err| err.to_string())?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let reader = MkvReader::try_new(stream, &FormatOptions::default())
        .map_err(|err| format!("the file is damaged: {err}"))?;
    Ok((reader, checked))
}

enum Codec {
    Decoder(Box<dyn Decoder>),
    Opus {
        codec: Box<opus::Codec>,
        /// Whether the channels are in the order of Vorbis, and go out in
        /// the order of WAV.
        vorbis_order: bool,
    },
}

/// A Matroska file as a source of samples.
pub(crate) struct MkaSource {
    path: PathBuf,
    reader: MkvReader,
    track: u32,
    codec: Codec,
    time_base: TimeBase,
    /// The channels and the rate, from the first packet that decodes. A
    /// packet that decodes to others ends the source.
    spec: SignalSpec,
    total: Option<Duration>,
    /// The time the timestamps of the blocks count before the first sample
    /// that is heard: the codec delay of the track, or for Opus the pre-skip
    /// of its header. What a codec decodes before it is not heard.
    delay: f64,
    /// Where the first sample to give out is, in the time of the blocks: set
    /// at the start and by a seek, and taken by the first packet that
    /// decodes after it.
    from: Option<f64>,
    /// Frames still to leave out before the first one that is heard.
    skip: u64,
    buffer: Option<SampleBuffer<f32>>,
    samples: Vec<f32>,
    next: usize,
    done: bool,
}

impl MkaSource {
    pub(crate) fn open(path: &Path) -> Result<MkaSource, String> {
        let (reader, checked) = reader(path)?;
        let track = reader
            .tracks()
            .iter()
            .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or("the file has no audio track in a format the player plays")?;
        let mut params = track.codec_params.clone();
        let track = track.id;
        if PCM.contains(&params.codec) && params.max_frames_per_packet.is_none() {
            // The PCM decoder wants to know how many frames a packet may
            // hold, which the reader does not say: no more than fit in the
            // largest block.
            let channels = params
                .channels
                .or(params.channel_layout.map(|layout| layout.into_channels()))
                .map_or(0, |channels| channels.count() as u64);
            let frame = channels * u64::from(params.bits_per_sample.unwrap_or(0) / 8);
            if let Some(frames) = checked.largest_block.checked_div(frame) {
                let frames = frames + 1;
                if frames > MAX_PCM_FRAMES {
                    return Err("the file has a block larger than the player reads".to_string());
                }
                params.with_max_frames_per_packet(frames);
            }
        }
        let time_base = params
            .time_base
            .ok_or("the file is damaged: it states no time base")?;
        let total = params
            .n_frames
            .map(|frames| Duration::from(time_base.calc_time(frames)))
            .filter(|total| !total.is_zero());
        let stated = checked
            .delays
            .iter()
            .find(|(number, _)| *number == u64::from(track))
            .map(|(_, delay)| *delay as f64 / 1e9);
        let (codec, spec, delay) = if params.codec == CODEC_TYPE_OPUS {
            let head = opus::head(params.extra_data.as_deref().unwrap_or_default())?;
            let channels = Channels::from_bits_truncate((1u32 << head.channel_count.min(26)) - 1);
            let vorbis_order = head.mapping_family == 1 && head.channel_count > 2;
            let delay = stated.unwrap_or(f64::from(head.pre_skip) / f64::from(opus::RATE));
            let codec = Box::new(opus::Codec::new(&head)?);
            let codec = Codec::Opus {
                codec,
                vorbis_order,
            };
            (codec, Some(SignalSpec::new(opus::RATE, channels)), delay)
        } else {
            let decoder = symphonia::default::get_codecs()
                .make(&params, &DecoderOptions::default())
                .map_err(|err| format!("the file has audio the player does not play: {err}"))?;
            (Codec::Decoder(decoder), None, stated.unwrap_or(0.0))
        };
        let mut source = MkaSource {
            path: path.to_path_buf(),
            reader,
            track,
            codec,
            time_base,
            spec: spec.unwrap_or_else(|| SignalSpec::new(0, Channels::empty())),
            total,
            delay,
            from: Some(delay),
            skip: 0,
            buffer: None,
            samples: Vec::new(),
            next: 0,
            done: false,
        };
        source.decode_next(spec.is_none());
        if source.next >= source.samples.len() {
            return Err("the file has no audio that decodes".to_string());
        }
        Ok(source)
    }

    fn channels(&self) -> usize {
        self.spec.channels.count().max(1)
    }

    /// Decode packets of the track until one gives samples to hear. At the
    /// end of the file, or on an error that is not in one packet, the source
    /// ends. With `first`, the first packet that decodes sets the channels
    /// and the rate.
    fn decode_next(&mut self, mut first: bool) {
        loop {
            self.samples.clear();
            self.next = 0;
            let packet = match self.reader.next_packet() {
                Ok(packet) => packet,
                Err(_) => {
                    self.done = true;
                    return;
                }
            };
            if packet.track_id() != self.track {
                continue;
            }
            let frames = match &mut self.codec {
                Codec::Opus {
                    codec,
                    vorbis_order,
                } => {
                    let channels = self.spec.channels.count();
                    self.samples.resize(opus::MAX_FRAME * channels, 0.0);
                    let Ok(frames) = codec.decode(&packet.data, &mut self.samples) else {
                        continue;
                    };
                    let frames = frames.min(opus::MAX_FRAME);
                    self.samples.truncate(frames * channels);
                    if *vorbis_order {
                        opus::to_wav_order(&mut self.samples, channels);
                    }
                    frames
                }
                Codec::Decoder(decoder) => {
                    let decoded = match decoder.decode(&packet) {
                        Ok(decoded) => decoded,
                        // A packet that does not decode is passed over.
                        Err(Error::DecodeError(_)) => continue,
                        Err(_) => {
                            self.done = true;
                            return;
                        }
                    };
                    let spec = *decoded.spec();
                    if decoded.frames() == 0 {
                        continue;
                    }
                    if first {
                        self.spec = spec;
                        first = false;
                    } else if spec != self.spec {
                        self.done = true;
                        return;
                    }
                    let fits = self.buffer.as_ref().is_some_and(|buffer| {
                        buffer.capacity() >= decoded.capacity() * spec.channels.count()
                    });
                    if !fits {
                        self.buffer = Some(SampleBuffer::new(decoded.capacity() as u64, spec));
                    }
                    let Some(buffer) = self.buffer.as_mut() else {
                        continue;
                    };
                    buffer.copy_interleaved_ref(decoded);
                    self.samples.extend_from_slice(buffer.samples());
                    self.samples.len() / spec.channels.count().max(1)
                }
            };
            if frames == 0 {
                continue;
            }
            if let Some(from) = self.from.take() {
                // The packet's samples start at its timestamp, less the delay.
                let at = self.time_base.calc_time(packet.ts());
                let mut ahead = from - (at.seconds as f64 + at.frac);
                // Less than half a tick of the timestamps is their rounding:
                // a decoder that gives nothing for its first packet has left
                // the delay out already.
                let tick = f64::from(self.time_base.numer) / f64::from(self.time_base.denom);
                if ahead.abs() < tick / 2.0 {
                    ahead = 0.0;
                }
                self.skip = (ahead * f64::from(self.spec.rate)).round().max(0.0) as u64;
            }
            let left_out = self.skip.min(frames as u64);
            self.skip -= left_out;
            self.next = left_out as usize * self.channels();
            if self.next < self.samples.len() {
                return;
            }
        }
    }
}

impl Iterator for MkaSource {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(sample) = self.samples.get(self.next) {
                self.next += 1;
                return Some(*sample);
            }
            if self.done {
                return None;
            }
            self.decode_next(false);
        }
    }
}

impl rodio::Source for MkaSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        let channels = u16::try_from(self.channels()).unwrap_or(u16::MAX);
        rodio::ChannelCount::new(channels).unwrap_or(rodio::ChannelCount::MIN)
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        rodio::SampleRate::new(self.spec.rate).unwrap_or(rodio::SampleRate::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total
    }

    /// The file is read again from its start: the reader seeks only forward
    /// in a file without Cues. Decoding starts up to 320 ms before `pos`, so
    /// a codec that needs the packets before has them, and what comes before
    /// `pos` is not given out.
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        let failed = |err: String| {
            rodio::source::SeekError::Other(std::sync::Arc::new(std::io::Error::other(err)))
        };
        self.done = false;
        let (mut reader, _) = reader(&self.path).map_err(failed)?;
        match &mut self.codec {
            Codec::Decoder(decoder) => decoder.reset(),
            Codec::Opus { codec, .. } => codec.reset().map_err(|err| failed(err.to_string()))?,
        }
        let target = pos.as_secs_f64() + self.delay;
        let start = target - opus::PREROLL as f64 / f64::from(opus::RATE);
        if start > 0.0 {
            let to = SeekTo::Time {
                time: Duration::from_secs_f64(start).into(),
                track_id: Some(self.track),
            };
            if reader.seek(SeekMode::Accurate, to).is_err() {
                // Past the end, or a seek the file cannot take: the source
                // ends there.
                self.done = true;
            }
        }
        self.reader = reader;
        self.from = Some(target);
        self.samples.clear();
        self.next = 0;
        if !self.done {
            self.decode_next(false);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::Source;

    const MS: u64 = 1_000_000;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/mka")
            .join(name)
    }

    fn file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tagrex-mka-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn decode(path: &Path) -> (u16, u32, Vec<f32>) {
        let source = crate::open_decoder(path).expect("the file opens");
        let channels = source.channels().get();
        let rate = source.sample_rate().get();
        (channels, rate, source.collect())
    }

    fn decode_from(path: &Path, secs: f64) -> Vec<f32> {
        let mut source = crate::open_decoder(path).expect("the file opens");
        source
            .try_seek(Duration::from_secs_f64(secs))
            .expect("the seek works");
        source.collect()
    }

    fn refusal(path: &Path) -> String {
        let err = crate::open_decoder(path).err().expect("the file opened");
        assert!(crate::waveform(path).is_err(), "a waveform was drawn");
        err
    }

    // An EBML element with an 8-byte size.
    fn el(id: u32, body: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = id
            .to_be_bytes()
            .into_iter()
            .skip_while(|b| *b == 0)
            .collect();
        out.push(0x01);
        out.extend_from_slice(&(body.len() as u64).to_be_bytes()[1..]);
        out.extend_from_slice(body);
        out
    }

    fn uint(id: u32, value: u64) -> Vec<u8> {
        el(id, &value.to_be_bytes())
    }

    fn float(id: u32, value: f64) -> Vec<u8> {
        el(id, &value.to_be_bytes())
    }

    fn ebml_header() -> Vec<u8> {
        el(0x1A45_DFA3, &el(0x4282, b"matroska"))
    }

    fn info(duration_ms: f64) -> Vec<u8> {
        el(
            0x1549_A966,
            &[uint(0x2A_D7B1, MS), float(0x4489, duration_ms)].concat(),
        )
    }

    fn tracks(codec: &str, extra: &[Vec<u8>]) -> Vec<u8> {
        let entry = [
            uint(0xD7, 1),
            uint(0x73C5, 1),
            uint(0x83, 2),
            el(0x86, codec.as_bytes()),
            extra.concat(),
        ]
        .concat();
        el(0x1654_AE6B, &el(0xAE, &entry))
    }

    fn audio(rate: f64, channels: u64, bits: Option<u64>) -> Vec<u8> {
        let mut body = [float(0xB5, rate), uint(0x9F, channels)].concat();
        if let Some(bits) = bits {
            body.extend(uint(0x6264, bits));
        }
        el(0xE1, &body)
    }

    fn simple_block(ts: i16, flags: u8, data: &[u8]) -> Vec<u8> {
        el(
            0xA3,
            &[&[0x81][..], &ts.to_be_bytes(), &[flags], data].concat(),
        )
    }

    fn cluster(ts: u64, blocks: &[Vec<u8>]) -> Vec<u8> {
        el(0x1F43_B675, &[uint(0xE7, ts), blocks.concat()].concat())
    }

    fn segment(children: &[Vec<u8>]) -> Vec<u8> {
        el(0x1853_8067, &children.concat())
    }

    /// One second of a 16-bit mono tone at 8 kHz.
    fn pcm_samples() -> Vec<i16> {
        (0..8000)
            .map(|i| ((i as f32 * 0.07).sin() * 12000.0 + (i % 97) as f32) as i16)
            .collect()
    }

    fn le(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    /// A PCM file in 50 ms blocks, laced as `flags` says.
    fn pcm_file(blocks: Vec<Vec<u8>>, before: &[Vec<u8>], after: &[u8]) -> Vec<u8> {
        let track = tracks("A_PCM/INT/LIT", &[audio(8000.0, 1, Some(16))]);
        let mut children = before.to_vec();
        children.extend([info(1000.0), track, cluster(0, &blocks)]);
        [ebml_header(), segment(&children), after.to_vec()].concat()
    }

    fn pcm_blocks() -> Vec<Vec<u8>> {
        pcm_samples()
            .chunks(400)
            .enumerate()
            .map(|(k, chunk)| simple_block(50 * k as i16, 0x80, &le(chunk)))
            .collect()
    }

    fn expected() -> Vec<f32> {
        pcm_samples()
            .iter()
            .map(|s| f32::from(*s) / 32768.0)
            .collect()
    }

    #[test]
    fn pcm_decodes_to_its_samples_and_seeks_to_one() {
        let path = file("pcm.mka", &pcm_file(pcm_blocks(), &[], &[]));
        let (channels, rate, samples) = decode(&path);
        assert_eq!((channels, rate), (1, 8000));
        assert_eq!(samples, expected());
        assert_eq!(decode_from(&path, 0.5), expected()[4000..]);
        assert_eq!(decode_from(&path, 0.123), expected()[984..]);
        assert!(decode_from(&path, 5.0).is_empty());
    }

    #[test]
    fn laced_blocks_decode_to_the_same_samples() {
        let samples = pcm_samples();
        for flags in [0x82u8, 0x84, 0x86] {
            let blocks: Vec<Vec<u8>> = samples
                .chunks(800)
                .enumerate()
                .map(|(k, chunk)| {
                    let (a, b) = chunk.split_at(400);
                    let sizes: &[u8] = match flags {
                        // Xiph: 800 is 255 + 255 + 255 + 35.
                        0x82 => &[1, 255, 255, 255, 35],
                        // Fixed: two frames of the same size.
                        0x84 => &[1],
                        // EBML: 800 in two bytes.
                        _ => &[1, 0x43, 0x20],
                    };
                    let data = [sizes, &le(a), &le(b)].concat();
                    simple_block(100 * k as i16, flags, &data)
                })
                .collect();
            let path = file(&format!("laced-{flags}.mka"), &pcm_file(blocks, &[], &[]));
            assert_eq!(decode(&path).2, expected(), "lacing {flags:#x}");
        }
    }

    #[test]
    fn frames_larger_than_their_block_are_refused() {
        let frame = le(&pcm_samples()[..400]);
        let cases: [(&str, Vec<u8>); 3] = [
            // Xiph: one frame of 100 * 255 bytes in a block of about 900.
            (
                "xiph",
                [vec![1], vec![255; 100], vec![0], frame.clone()].concat(),
            ),
            // EBML: a size of the largest value.
            ("ebml-max", [vec![1, 0xFF], frame.clone()].concat()),
            // EBML: 10 bytes, then 20 fewer: a negative size.
            (
                "ebml-negative",
                [vec![2, 0x8A, 0xAB], frame.clone()].concat(),
            ),
        ];
        for (name, data) in cases {
            let flags = if name == "xiph" { 0x82 } else { 0x86 };
            let blocks = vec![simple_block(0, flags, &data)];
            let path = file(&format!("{name}.mka"), &pcm_file(blocks, &[], &[]));
            let err = refusal(&path);
            assert!(err.contains("frames larger"), "{name}: {err}");
        }
    }

    #[test]
    fn an_element_past_its_parent_or_the_file_is_refused() {
        // A block that states 100 bytes more than its cluster holds.
        let mut bytes = pcm_file(pcm_blocks(), &[], &[]);
        let block = simple_block(0, 0x80, &le(&pcm_samples()[..400]));
        let at = bytes
            .windows(block.len())
            .position(|w| w == block.as_slice())
            .unwrap();
        bytes[at + 8] += 100;
        assert!(refusal(&file("past-parent.mka", &bytes)).contains("runs past"));

        // A file cut short.
        let bytes = pcm_file(pcm_blocks(), &[], &[]);
        let cut = file("cut.mka", &bytes[..bytes.len() - 10]);
        assert!(refusal(&cut).contains("runs past"));

        // The 141-byte file of #956: the first element states 1.2e18 bytes.
        let named_aac = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/matroska-data-named-aac.aac");
        refusal(&named_aac);
    }

    #[test]
    fn an_unknown_size_is_taken_only_where_the_reader_can_end_it() {
        // A Cluster of unknown size at the end of the segment plays.
        let mut open_cluster = vec![0x1F, 0x43, 0xB6, 0x75, 0xFF];
        open_cluster.extend(uint(0xE7, 0));
        open_cluster.extend(pcm_blocks().concat());
        let track = tracks("A_PCM/INT/LIT", &[audio(8000.0, 1, Some(16))]);
        let mut open_segment = vec![0x18, 0x53, 0x80, 0x67, 0xFF];
        open_segment.extend([info(1000.0), track.clone(), open_cluster].concat());
        let path = file("open.mka", &[ebml_header(), open_segment].concat());
        assert_eq!(decode(&path).2, expected());

        // A block of unknown size is not.
        let mut open_block = vec![0xA3, 0xFF, 0x81, 0, 0, 0x80];
        open_block.extend(le(&pcm_samples()[..400]));
        let bytes = [
            ebml_header(),
            segment(&[
                info(1000.0),
                track,
                el(0x1F43_B675, &[uint(0xE7, 0), open_block].concat()),
            ]),
        ]
        .concat();
        assert!(refusal(&file("open-block.mka", &bytes)).contains("unknown size"));
    }

    /// `bytes` with the 8-byte size field of the element whose ID starts
    /// at `at` written as the unknown size in `width` bytes.
    fn unknown_size(bytes: &[u8], at: usize, width: usize) -> Vec<u8> {
        let mut size = vec![0xFF; width];
        size[0] = 0xFF >> (width - 1);
        [&bytes[..at + 4], &size[..], &bytes[at + 12..]].concat()
    }

    #[test]
    fn a_segment_of_unknown_size_plays_in_any_length_of_its_size_field() {
        let at = ebml_header().len();
        for width in 1..=8 {
            // Cues positions count from the start of the segment's data, so
            // they hold whatever the length of its size field.
            let bytes = unknown_size(&cues_file(0), at, width);
            let path = file(&format!("open-segment-{width}.mka"), &bytes);
            assert_eq!(decode(&path).2, expected(), "width {width}");
            assert_eq!(decode_from(&path, 0.5), expected()[4000..], "width {width}");
            assert!(crate::waveform(&path).is_ok(), "width {width}");
        }
        // Damage in such a segment is still refused.
        let bytes = unknown_size(&cues_file(1), at, 8);
        let err = refusal(&file("open-segment-damaged.mka", &bytes));
        assert!(err.contains("middle of an element"), "{err}");
        // A Cluster whose unknown size is longer than one byte is not
        // taken: the reader reads it as a size past the end of the file.
        let cluster_at = at
            + 12
            + info(1000.0).len()
            + tracks("A_PCM/INT/LIT", &[audio(8000.0, 1, Some(16))]).len();
        let bytes = unknown_size(&cues_file(0), cluster_at, 8);
        refusal(&file("open-cluster-8.mka", &bytes));
    }

    #[test]
    fn what_follows_the_segment_is_checked_too() {
        let void = el(0xEC, &[0; 16]);
        let path = file("void-after.mka", &pcm_file(pcm_blocks(), &[], &void));
        assert_eq!(decode(&path).2, expected());
        let junk = [0x00, 0x13, 0x37, 0x42];
        refusal(&file("junk-after.mka", &pcm_file(pcm_blocks(), &[], &junk)));
        // Tags whose size states more than the file holds, after the segment.
        let tags = [vec![0x12, 0x54, 0xC3, 0x67, 0x08], vec![0xFF; 7]].concat();
        let err = refusal(&file("tags-after.mka", &pcm_file(pcm_blocks(), &[], &tags)));
        assert!(err.contains("runs past"), "{err}");
    }

    #[test]
    fn a_master_of_no_size_passes_the_check() {
        // An empty Tags element: the reader reads on past it, over elements
        // the check has checked, so the check lets it through.
        let path = file(
            "empty-tags.mka",
            &pcm_file(pcm_blocks(), &[el(0x1254_C367, &[])], &[]),
        );
        assert!(check::check(&path).is_ok());
        // The reader then refuses it or plays it; it does not fail.
        let _ = crate::open_decoder(&path).map(|source| source.count());
    }

    #[test]
    fn masters_nested_past_any_real_file_are_refused() {
        let mut nested = uint(0xFB, 0);
        for _ in 0..200 {
            nested = el(0xA0, &nested);
        }
        let blocks = [pcm_blocks(), vec![nested]].concat();
        let err = refusal(&file("deep.mka", &pcm_file(blocks, &[], &[])));
        assert!(err.contains("too deep"), "{err}");
    }

    /// A SeekHead whose one entry names the Tracks at `offset` bytes past
    /// their start.
    fn seek_head_file(offset: u64) -> Vec<u8> {
        // The SeekHead is first in the segment; Info follows, then Tracks.
        let seek_head_len = el(
            0x114D_9B74,
            &el(
                0x4DBB,
                &[el(0x53AB, &[0x16, 0x54, 0xAE, 0x6B]), uint(0x53AC, 0)].concat(),
            ),
        )
        .len() as u64;
        let tracks_at = seek_head_len + info(1000.0).len() as u64;
        let seek_head = el(
            0x114D_9B74,
            &el(
                0x4DBB,
                &[
                    el(0x53AB, &[0x16, 0x54, 0xAE, 0x6B]),
                    uint(0x53AC, tracks_at.wrapping_add(offset)),
                ]
                .concat(),
            ),
        );
        pcm_file(pcm_blocks(), &[seek_head], &[])
    }

    #[test]
    fn a_seek_head_must_point_at_the_start_of_an_element() {
        let path = file("seek-head.mka", &seek_head_file(0));
        assert_eq!(decode(&path).2, expected());
        let err = refusal(&file("seek-head-middle.mka", &seek_head_file(3)));
        assert!(err.contains("middle of an element"), "{err}");
        let err = refusal(&file("seek-head-far.mka", &seek_head_file(u64::MAX - 8)));
        assert!(
            err.contains("past its end") || err.contains("middle"),
            "{err}"
        );
    }

    /// Cues after the cluster, with one point at `offset` bytes past the
    /// cluster's start.
    fn cues_file(offset: u64) -> Vec<u8> {
        let cluster_at = (info(1000.0).len()
            + tracks("A_PCM/INT/LIT", &[audio(8000.0, 1, Some(16))]).len())
            as u64;
        let cue = el(
            0xBB,
            &[
                uint(0xB3, 0),
                el(
                    0xB7,
                    &[uint(0xF7, 1), uint(0xF1, cluster_at + offset)].concat(),
                ),
            ]
            .concat(),
        );
        let track = tracks("A_PCM/INT/LIT", &[audio(8000.0, 1, Some(16))]);
        let children = [
            info(1000.0),
            track,
            cluster(0, &pcm_blocks()),
            el(0x1C53_BB6B, &cue),
        ];
        [ebml_header(), segment(&children)].concat()
    }

    #[test]
    fn cues_must_point_at_the_start_of_an_element() {
        let path = file("cues.mka", &cues_file(0));
        assert_eq!(decode_from(&path, 0.5), expected()[4000..]);
        let err = refusal(&file("cues-middle.mka", &cues_file(1)));
        assert!(err.contains("middle of an element"), "{err}");
    }

    #[test]
    fn codec_data_the_reader_would_misread_is_refused() {
        // Vorbis headers whose sizes state more than the codec data holds.
        let private = el(0x63A2, &[2, 255, 255, 10, 1, 2, 3, 4, 5]);
        let bytes = [
            ebml_header(),
            segment(&[
                info(1000.0),
                tracks("A_VORBIS", &[private, audio(44100.0, 2, None)]),
                cluster(0, &pcm_blocks()),
            ]),
        ]
        .concat();
        let err = refusal(&file("vorbis-private.mka", &bytes));
        assert!(err.contains("Vorbis headers"), "{err}");

        // FLAC data whose first block is empty padding: the reader would
        // skip it again and again.
        let private = el(0x63A2, b"fLaC\x01\x00\x00\x00");
        let bytes = [
            ebml_header(),
            segment(&[
                info(1000.0),
                tracks("A_FLAC", &[private, audio(44100.0, 2, None)]),
                cluster(0, &pcm_blocks()),
            ]),
        ]
        .concat();
        let err = refusal(&file("flac-private.mka", &bytes));
        assert!(err.contains("stream information"), "{err}");
    }

    #[test]
    fn a_pcm_block_too_large_for_the_decoder_is_refused() {
        let big = vec![0u8; 2 * (MAX_PCM_FRAMES as usize + 10)];
        let blocks = vec![simple_block(0, 0x80, &big)];
        let err = refusal(&file("big-block.mka", &pcm_file(blocks, &[], &[])));
        assert!(err.contains("block larger"), "{err}");
    }

    /// A stereo tone encoded to Opus packets of 20 ms, with the pre-skip of
    /// the encoder, and the samples the packets decode to, pre-skip left out.
    fn opus_stream() -> (Vec<Vec<u8>>, u16, Vec<f32>) {
        use opus_pure::{Application, OpusDecoder, OpusEncoder, OpusHead};
        const FRAME: usize = 960;
        let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        let pre_skip = OpusHead::for_encoder(&encoder, 48_000).pre_skip;
        let input: Vec<f32> = (0..FRAME * 50)
            .flat_map(|i| {
                let t = i as f32 / 48_000.0;
                [0.3 * (t * 2765.0).sin(), 0.2 * (t * 1500.0).sin()]
            })
            .collect();
        let mut decoder = OpusDecoder::new(48_000, 2).unwrap();
        let mut packets = Vec::new();
        let mut decoded = Vec::new();
        let mut out = vec![0.0f32; FRAME * 2];
        for pcm in input.chunks(FRAME * 2) {
            let mut packet = vec![0u8; 4000];
            let len = encoder.encode(pcm, FRAME, &mut packet).unwrap();
            packet.truncate(len);
            let n = decoder.decode(&packet, FRAME, &mut out).unwrap();
            decoded.extend_from_slice(&out[..n * 2]);
            packets.push(packet);
        }
        decoded.drain(..usize::from(pre_skip) * 2);
        (packets, pre_skip, decoded)
    }

    fn opus_head(pre_skip: u16) -> Vec<u8> {
        [
            &b"OpusHead"[..],
            &[1, 2],
            &pre_skip.to_le_bytes(),
            &48_000u32.to_le_bytes(),
            &[0, 0, 0],
        ]
        .concat()
    }

    #[test]
    fn opus_decodes_with_its_codec_delay_left_out() {
        let (packets, pre_skip, reference) = opus_stream();
        let blocks: Vec<Vec<u8>> = packets
            .iter()
            .enumerate()
            .map(|(k, packet)| simple_block(20 * k as i16, 0x80, packet))
            .collect();
        let delay = u64::from(pre_skip) * 1_000_000_000 / 48_000;
        let track = tracks(
            "A_OPUS",
            &[
                el(0x63A2, &opus_head(pre_skip)),
                uint(0x56AA, delay),
                audio(48_000.0, 2, None),
            ],
        );
        let bytes = [
            ebml_header(),
            segment(&[info(1000.0), track, cluster(0, &blocks)]),
        ]
        .concat();
        let path = file("opus.mka", &bytes);
        let (channels, rate, samples) = decode(&path);
        assert_eq!((channels, rate), (2, 48_000));
        assert_eq!(samples, reference);

        // After a seek the decoder starts 320 ms early, so the samples
        // differ a little from those of a decode from the start.
        let after = decode_from(&path, 0.5);
        let start = 24_000 * 2;
        assert_eq!(after.len(), reference.len() - start);
        let worst = after
            .iter()
            .zip(&reference[start..])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-3, "differs by {worst}");
    }

    #[test]
    fn files_of_each_codec_play_and_seek() {
        // Name, channels, rate, frames at least, frames at most (padding).
        let cases = [
            ("flac.mka", 1, 16_000, 8000, 8000),
            ("vorbis.mka", 2, 16_000, 8000, 8000 + 256),
            ("aac.mka", 1, 16_000, 8000, 8000 + 1024),
            ("mp3.mka", 1, 16_000, 8000, 8000 + 1152),
            ("opus.mka", 1, 48_000, 24_000, 24_000 + 960),
        ];
        for (name, channels, rate, least, most) in cases {
            let path = fixture(name);
            let (got_channels, got_rate, samples) = decode(&path);
            assert_eq!((got_channels, got_rate), (channels, rate), "{name}");
            let frames = samples.len() / usize::from(channels);
            assert!((least..=most).contains(&frames), "{name}: {frames} frames");
            // A seek to 0.25 s lands within a millisecond, the precision of
            // the timestamps of these files.
            let after = decode_from(&path, 0.25).len() / usize::from(channels);
            let expected = frames - rate as usize / 4;
            let slack = rate as usize / 1000;
            assert!(
                after.abs_diff(expected) <= slack,
                "{name}: {after} frames after the seek, {expected} expected"
            );
            assert!(crate::waveform(&path).is_ok(), "{name}");
        }
    }

    #[test]
    fn flac_and_vorbis_decode_as_they_do_in_their_own_containers() {
        assert_eq!(
            decode(&fixture("flac.mka")).2,
            decode(&fixture("flac.flac")).2
        );
        assert_eq!(
            decode(&fixture("vorbis.mka")).2,
            decode(&fixture("vorbis.ogg")).2
        );
    }

    #[test]
    fn a_codec_the_player_does_not_decode_is_refused_like_in_any_file() {
        refusal(&fixture("ac3.mka"));
    }
}
