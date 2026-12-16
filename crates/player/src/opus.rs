//! Opus audio in Ogg (#1027).
//!
//! The decoder behind rodio has no Opus codec and takes no codec of ours, so
//! an Ogg file whose stream is Opus is decoded here: the Ogg pages and the
//! Opus packets through `opus-pure`, a decoder written in Rust. The rest of the
//! player sees a [`rodio::Source`] like any other.
//!
//! What RFC 7845 asks of a player is done here: the pre-skip of the header is
//! left out, the output gain of the header is applied, and the last page's
//! granule position cuts the padding off the end. A seek starts decoding 320
//! ms before the position, so the decoder has settled when the first sample
//! is heard.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::time::Duration;

use opus_pure::{OggOpusReader, OggPacket, OpusDecoder, OpusHead};

/// Opus decodes at 48 kHz, whatever rate the stream was made from.
pub(crate) const RATE: u32 = 48_000;
/// How far before a seek position decoding starts: 320 ms. RFC 7845 (4.6)
/// asks for at least 80 ms; a surround stream measured against a decode
/// from the start still differed for about 150 ms after that, and was the
/// same after 320 ms. Decoding the extra time takes less than a millisecond.
pub(crate) const PREROLL: u64 = 15_360;
/// The most samples per channel one packet decodes to: 120 ms.
pub(crate) const MAX_FRAME: usize = 5_760;
/// The most channels a stream may have here: mapping family 1 goes to 8.
const MAX_CHANNELS: usize = 8;

/// For each channel count, where each output channel comes from. A surround
/// stream holds its channels in the order of Vorbis (front left, centre,
/// front right, ...); the audio output takes them in the order of WAV (front
/// left, front right, centre, LFE, ...).
const WAV_ORDER: [&[usize]; MAX_CHANNELS + 1] = [
    &[],
    &[0],
    &[0, 1],
    &[0, 2, 1],
    &[0, 1, 2, 3],
    &[0, 2, 1, 3, 4],
    &[0, 2, 1, 5, 3, 4],
    &[0, 2, 1, 6, 5, 3, 4],
    &[0, 2, 1, 7, 5, 6, 3, 4],
];

/// Whether the file at `path` is an Ogg stream whose first packet is an Opus
/// header. Reads only the first page's start.
pub(crate) fn is_ogg_opus(path: &Path) -> bool {
    let mut start = [0u8; 27 + 255 + 8];
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut read = 0;
    while read < start.len() {
        match file.read(&mut start[read..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => read += n,
        }
    }
    let start = &start[..read];
    if start.len() < 27 || &start[..4] != b"OggS" {
        return false;
    }
    let segments = usize::from(start[26]);
    start
        .get(27 + segments..27 + segments + 8)
        .is_some_and(|magic| magic == b"OpusHead")
}

/// The decoders of a stream: one for mono and stereo, one per Opus stream of
/// a surround layout, with the table of which decoded channel each output
/// channel takes (RFC 7845, 5.1.1).
pub(crate) enum Codec {
    One(Box<OpusDecoder>),
    Many {
        /// The coupled streams first, two channels each, then the mono ones.
        decoders: Vec<OpusDecoder>,
        coupled: usize,
        /// For each output channel, the decoded channel it takes, or 255
        /// for silence.
        mapping: Vec<u8>,
        /// The channels of one stream, before they go to the output.
        stream: Vec<f32>,
        /// One stream's packet, without its self-delimiting length.
        plain: Vec<u8>,
    },
}

impl Codec {
    pub(crate) fn new(head: &OpusHead) -> Result<Codec, String> {
        let channels = usize::from(head.channel_count);
        if head.mapping_family == 0 {
            return head
                .decoder(RATE as i32)
                .map(|decoder| Codec::One(Box::new(decoder)))
                .map_err(|err| err.to_string());
        }
        if channels > MAX_CHANNELS {
            return Err(format!(
                "it has {channels} channels; Opus plays with up to {MAX_CHANNELS}"
            ));
        }
        let gain = i32::from(head.output_gain_q8);
        let coupled = usize::from(head.coupled_count);
        let mut decoders = Vec::new();
        for index in 0..usize::from(head.stream_count) {
            let mut decoder = OpusDecoder::new(RATE as i32, if index < coupled { 2 } else { 1 })
                .map_err(|err| err.to_string())?;
            decoder.gain_q8 = gain;
            decoders.push(decoder);
        }
        Ok(Codec::Many {
            decoders,
            coupled,
            mapping: head.channel_mapping.clone(),
            stream: vec![0.0; MAX_FRAME * 2],
            plain: Vec::new(),
        })
    }

    pub(crate) fn decode(&mut self, packet: &[u8], output: &mut [f32]) -> opus_pure::Result<usize> {
        let (decoders, coupled, mapping, stream, plain) = match self {
            Codec::One(decoder) => return decoder.decode(packet, MAX_FRAME, output),
            Codec::Many {
                decoders,
                coupled,
                mapping,
                stream,
                plain,
            } => (decoders, *coupled, mapping, stream, plain),
        };
        let channels = mapping.len();
        let count = decoders.len();
        let mut rest = packet;
        let mut samples = None;
        for (index, decoder) in decoders.iter_mut().enumerate() {
            // Every stream but the last is self-delimited (RFC 6716, B).
            let data = if index + 1 < count {
                let used = undelimit(rest, plain).ok_or(opus_pure::Error::InvalidStream(
                    "a multistream packet is damaged",
                ))?;
                rest = &rest[used..];
                plain.as_slice()
            } else {
                rest
            };
            let width = if index < coupled { 2 } else { 1 };
            let decoded = decoder.decode(data, MAX_FRAME, &mut stream[..MAX_FRAME * width])?;
            if samples.is_some_and(|n| n != decoded) {
                return Err(opus_pure::Error::InvalidStream(
                    "the streams of a packet differ in length",
                ));
            }
            samples = Some(decoded);
            // The decoded channels of this stream, as the mapping counts them.
            let first = if index < coupled {
                index * 2
            } else {
                coupled * 2 + (index - coupled)
            };
            for (out, from) in mapping.iter().enumerate() {
                let from = usize::from(*from);
                if (first..first + width).contains(&from) {
                    let lane = from - first;
                    for frame in 0..decoded {
                        output[frame * channels + out] = stream[frame * width + lane];
                    }
                }
            }
        }
        let samples = samples.unwrap_or(0);
        for (out, from) in mapping.iter().enumerate() {
            if *from == 255 {
                for frame in 0..samples {
                    output[frame * channels + out] = 0.0;
                }
            }
        }
        Ok(samples)
    }

    pub(crate) fn reset(&mut self) -> opus_pure::Result<()> {
        match self {
            Codec::One(decoder) => decoder.reset_state(),
            Codec::Many { decoders, .. } => {
                decoders.iter_mut().try_for_each(OpusDecoder::reset_state)
            }
        }
    }
}

/// Put the channels of each frame of a surround stream from the order of
/// Vorbis into the order of WAV.
pub(crate) fn to_wav_order(samples: &mut [f32], channels: usize) {
    let order = WAV_ORDER[channels.min(MAX_CHANNELS)];
    let mut frame = [0.0f32; MAX_CHANNELS];
    for chunk in samples.chunks_exact_mut(channels) {
        frame[..channels].copy_from_slice(chunk);
        for (out, from) in chunk.iter_mut().zip(order) {
            *out = frame[*from];
        }
    }
}

/// The Opus header in `data`, as a container other than Ogg holds it: the
/// codec data of a Matroska track. Refused as RFC 7845 (5.1) asks.
pub(crate) fn head(data: &[u8]) -> Result<OpusHead, String> {
    let damaged = |what: &str| format!("the file is damaged: its Opus header {what}");
    if data.len() < 19 || &data[..8] != b"OpusHead" {
        return Err(damaged("does not read"));
    }
    if data[8] >> 4 != 0 {
        return Err(damaged("has a version the player does not read"));
    }
    let channel_count = data[9];
    let mapping_family = data[18];
    let (stream_count, coupled_count, channel_mapping) = if mapping_family == 0 {
        if channel_count == 0 || channel_count > 2 {
            return Err(damaged("states a channel count its layout does not allow"));
        }
        (1, channel_count - 1, Vec::new())
    } else {
        let mapping = data
            .get(21..21 + usize::from(channel_count))
            .ok_or_else(|| damaged("ends before its channel table"))?;
        let (streams, coupled) = (data[19], data[20]);
        if channel_count == 0 || streams == 0 || coupled > streams {
            return Err(damaged("states streams its layout does not allow"));
        }
        let decoded = usize::from(streams) + usize::from(coupled);
        if mapping
            .iter()
            .any(|channel| *channel != 255 && usize::from(*channel) >= decoded)
        {
            return Err(damaged("names a stream it does not have"));
        }
        (streams, coupled, mapping.to_vec())
    };
    Ok(OpusHead {
        channel_count,
        pre_skip: u16::from_le_bytes([data[10], data[11]]),
        input_sample_rate: u32::from_le_bytes([data[12], data[13], data[14], data[15]]),
        output_gain_q8: i16::from_le_bytes([data[16], data[17]]),
        mapping_family,
        stream_count,
        coupled_count,
        channel_mapping,
    })
}

/// A frame length of an Opus packet: one byte below 252, else two.
fn length(data: &[u8]) -> Option<(usize, usize)> {
    let first = usize::from(*data.first()?);
    if first < 252 {
        Some((first, 1))
    } else {
        Some((first + 4 * usize::from(*data.get(1)?), 2))
    }
}

/// Write the self-delimited Opus packet at the start of `data` into `plain`
/// as an undelimited one, and give how many bytes of `data` it takes
/// (RFC 6716, appendix B). The self-delimited form has one more length than
/// the plain one: the last frame's, or the size of every frame.
fn undelimit(data: &[u8], plain: &mut Vec<u8>) -> Option<usize> {
    plain.clear();
    let toc = *data.first()?;
    plain.push(toc);
    let mut at = 1;
    match toc & 3 {
        0 | 1 => {
            let (size, used) = length(&data[at..])?;
            at += used;
            let frames = if toc & 3 == 0 { 1 } else { 2 };
            let end = at.checked_add(size.checked_mul(frames)?)?;
            plain.extend_from_slice(data.get(at..end)?);
            Some(end)
        }
        2 => {
            let (first, used) = length(&data[at..])?;
            plain.extend_from_slice(&data[at..at + used]);
            at += used;
            let (second, used) = length(&data[at..])?;
            at += used;
            let end = at.checked_add(first)?.checked_add(second)?;
            plain.extend_from_slice(data.get(at..end)?);
            Some(end)
        }
        _ => {
            let count_byte = *data.get(at)?;
            plain.push(count_byte);
            at += 1;
            let frames = usize::from(count_byte & 0x3F);
            let vbr = count_byte & 0x80 != 0;
            let mut padding = 0usize;
            if count_byte & 0x40 != 0 {
                loop {
                    let byte = *data.get(at)?;
                    plain.push(byte);
                    at += 1;
                    padding =
                        padding.checked_add(if byte == 255 { 254 } else { usize::from(byte) })?;
                    if byte != 255 {
                        break;
                    }
                }
            }
            let mut total = 0usize;
            if vbr {
                for _ in 0..frames.saturating_sub(1) {
                    let (size, used) = length(data.get(at..)?)?;
                    plain.extend_from_slice(&data[at..at + used]);
                    at += used;
                    total = total.checked_add(size)?;
                }
                let (last, used) = length(data.get(at..)?)?;
                at += used;
                total = total.checked_add(last)?;
            } else {
                let (size, used) = length(data.get(at..)?)?;
                at += used;
                total = size.checked_mul(frames)?;
            }
            let end = at.checked_add(total)?.checked_add(padding)?;
            plain.extend_from_slice(data.get(at..end)?);
            Some(end)
        }
    }
}

/// An Ogg Opus file as a source of samples.
pub(crate) struct OpusSource {
    reader: OggOpusReader<BufReader<File>>,
    codec: Codec,
    channels: rodio::ChannelCount,
    /// Whether the channels are in the order of Vorbis, which family 1
    /// states, and go out in the order of WAV.
    vorbis_order: bool,
    /// Where the samples of the next packet start, counted from the first
    /// sample the stream decodes to, pre-skip included.
    at: u64,
    /// The first sample to give out: the end of the pre-skip, or the seek
    /// position.
    from: u64,
    /// The sample after the last one, once the last page states it.
    end: Option<u64>,
    /// A packet read during a seek, to decode next.
    pending: Option<OggPacket>,
    decoded: Vec<f32>,
    /// The part of `decoded` still to give out, as indices into it.
    next: usize,
    stop: usize,
    done: bool,
}

impl OpusSource {
    pub(crate) fn open(path: &Path) -> Result<OpusSource, String> {
        let file = File::open(path).map_err(|err| err.to_string())?;
        let reader = OggOpusReader::new(BufReader::new(file)).map_err(|err| err.to_string())?;
        let head = reader.head().clone();
        let codec = Codec::new(&head)?;
        let channels = rodio::ChannelCount::new(u16::from(head.channel_count))
            .ok_or_else(|| "its Opus header states no channels".to_string())?;
        Ok(OpusSource {
            reader,
            codec,
            channels,
            vorbis_order: head.mapping_family == 1 && head.channel_count > 2,
            at: 0,
            from: u64::from(head.pre_skip),
            end: None,
            pending: None,
            decoded: vec![0.0; MAX_FRAME * usize::from(head.channel_count)],
            next: 0,
            stop: 0,
            done: false,
        })
    }

    fn pre_skip(&self) -> u64 {
        u64::from(self.reader.head().pre_skip)
    }

    /// Decode the next packet into `decoded`, and mark the part of it that
    /// is heard. At the end of the stream, or on a packet that does not
    /// read, the source ends.
    fn decode_next(&mut self) {
        let packet = match self.pending.take() {
            Some(packet) => packet,
            None => match self.reader.read_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) | Err(_) => {
                    self.done = true;
                    return;
                }
            },
        };
        let channels = usize::from(self.channels.get());
        let samples = match self.codec.decode(&packet.data, &mut self.decoded) {
            Ok(samples) => samples.min(MAX_FRAME) as u64,
            Err(_) => {
                self.done = true;
                return;
            }
        };
        if self.vorbis_order {
            to_wav_order(&mut self.decoded[..samples as usize * channels], channels);
        }
        let start = self.at;
        self.at += samples;
        if packet.end_of_stream {
            // The granule of the last page is where the audio ends; what the
            // last packet decodes past it is padding.
            if let Ok(granule) = u64::try_from(packet.page_granule) {
                self.end = Some(granule);
            }
            self.done = true;
        }
        let first = self.from.max(start);
        let last = self.end.unwrap_or(u64::MAX).min(start + samples);
        if first < last {
            self.next = (first - start) as usize * channels;
            self.stop = (last - start) as usize * channels;
        } else {
            self.next = 0;
            self.stop = 0;
        }
    }
}

impl Iterator for OpusSource {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.next < self.stop {
                let sample = self.decoded[self.next];
                self.next += 1;
                return Some(sample);
            }
            if self.done {
                return None;
            }
            self.decode_next();
        }
    }
}

impl rodio::Source for OpusSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        rodio::SampleRate::new(RATE).unwrap_or(rodio::SampleRate::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }

    /// Back to the start of the audio, then forward over whole pages up to
    /// 80 ms before `pos`, without decoding them: the granule of each page
    /// says where its last packet ends. From there the packets are decoded,
    /// and what comes before `pos` is not given out.
    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        let failed = |err: opus_pure::Error| {
            rodio::source::SeekError::Other(std::sync::Arc::new(std::io::Error::other(
                err.to_string(),
            )))
        };
        let pre_skip = self.pre_skip();
        let offset = (pos.as_secs_f64() * f64::from(RATE)) as u64;
        let target = pre_skip.saturating_add(offset);
        self.reader.rewind().map_err(failed)?;
        self.codec.reset().map_err(failed)?;
        self.at = 0;
        self.end = None;
        self.pending = None;
        self.next = 0;
        self.stop = 0;
        self.done = false;
        let threshold = target.saturating_sub(PREROLL);
        loop {
            let packet = match self.reader.read_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => {
                    self.done = true;
                    break;
                }
                Err(err) => return Err(failed(err)),
            };
            match u64::try_from(packet.page_granule) {
                Ok(granule) if granule <= threshold && !packet.end_of_stream => {
                    self.at = granule;
                }
                _ => {
                    self.pending = Some(packet);
                    break;
                }
            }
        }
        self.from = target.max(pre_skip);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opus_pure::{Application, OggOpusWriter, OpusEncoder, OpusMSEncoder};
    use rodio::Source;

    const FRAME: usize = 960;

    /// A tone per channel, each with its own pitch and level, interleaved.
    fn tones(channels: usize, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                (0..channels).map(move |c| {
                    let level = 0.1 + 0.08 * c as f32;
                    let pitch = 220.0 * (c + 1) as f32;
                    level * (2.0 * std::f32::consts::PI * pitch * i as f32 / RATE as f32).sin()
                })
            })
            .collect()
    }

    /// An Ogg Opus file of `samples` (interleaved), as an encoder writes it:
    /// the pre-skip of its delay, and a last granule that ends the audio
    /// where the samples end.
    fn ogg_opus(channels: usize, samples: &[f32], gain_q8: i16) -> Vec<u8> {
        // One encoder for a short test: its size does not matter.
        #[allow(clippy::large_enum_variant)]
        enum Encoder {
            One(OpusEncoder),
            Many(OpusMSEncoder),
        }
        let (mut encoder, mut head) = if channels <= 2 {
            let encoder = OpusEncoder::new(RATE as i32, channels, Application::Audio).unwrap();
            let head = OpusHead::for_encoder(&encoder, RATE);
            (Encoder::One(encoder), head)
        } else {
            let encoder = OpusMSEncoder::new(RATE as i32, channels, 1, Application::Audio).unwrap();
            let head = OpusHead::for_ms_encoder(&encoder, RATE);
            (Encoder::Many(encoder), head)
        };
        head.output_gain_q8 = gain_q8;
        let pre_skip = usize::from(head.pre_skip);
        let frames = samples.len() / channels;
        let total = frames + pre_skip;
        let packets = total.div_ceil(FRAME);
        let mut input = samples.to_vec();
        input.resize(packets * FRAME * channels, 0.0);
        let mut writer = OggOpusWriter::new(Vec::new(), head).unwrap();
        let mut packet = vec![0u8; 4000];
        for index in 0..packets {
            let pcm = &input[index * FRAME * channels..(index + 1) * FRAME * channels];
            let len = match &mut encoder {
                Encoder::One(encoder) => encoder.encode(pcm, FRAME, &mut packet).unwrap(),
                Encoder::Many(encoder) => encoder.encode(pcm, FRAME, &mut packet).unwrap(),
            };
            let duration = if index + 1 == packets {
                total - index * FRAME
            } else {
                FRAME
            };
            writer
                .write_packet_with_duration(&packet[..len], duration as u32)
                .unwrap();
        }
        writer.finish().unwrap()
    }

    fn file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tagrex-opus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn rms(samples: &[f32], channels: usize, channel: usize) -> f32 {
        let lane: Vec<f32> = samples
            .iter()
            .skip(channel)
            .step_by(channels)
            .copied()
            .collect();
        (lane.iter().map(|s| s * s).sum::<f32>() / lane.len() as f32).sqrt()
    }

    #[test]
    fn mono_and_stereo_decode_to_the_samples_written() {
        for channels in [1, 2] {
            let frames = RATE as usize + 123;
            let written = tones(channels, frames);
            let path = file(
                &format!("plain-{channels}.opus"),
                &ogg_opus(channels, &written, 0),
            );
            assert!(is_ogg_opus(&path));
            let source = OpusSource::open(&path).unwrap();
            assert_eq!(source.channels().get(), channels as u16);
            assert_eq!(source.sample_rate().get(), RATE);
            let decoded: Vec<f32> = source.collect();
            // The pre-skip is left out and the padding of the last packet
            // is cut off: the same number of samples comes back.
            assert_eq!(decoded.len(), written.len(), "{channels} channels");
            for channel in 0..channels {
                let ratio = rms(&decoded, channels, channel) / rms(&written, channels, channel);
                assert!((0.9..1.1).contains(&ratio), "{channels}: {ratio}");
            }
        }
    }

    #[test]
    fn the_output_gain_of_the_header_is_applied() {
        let written = tones(1, RATE as usize);
        let plain: Vec<f32> = OpusSource::open(&file("gain-0.opus", &ogg_opus(1, &written, 0)))
            .unwrap()
            .collect();
        // +6 dB, in Q7.8.
        let louder: Vec<f32> =
            OpusSource::open(&file("gain-6.opus", &ogg_opus(1, &written, 6 * 256)))
                .unwrap()
                .collect();
        let ratio = rms(&louder, 1, 0) / rms(&plain, 1, 0);
        assert!((ratio - 10f32.powf(6.0 / 20.0)).abs() < 0.01, "{ratio}");
    }

    #[test]
    fn surround_channels_go_out_in_wav_order() {
        for (channels, order) in WAV_ORDER.iter().enumerate().skip(3) {
            let written = tones(channels, RATE as usize / 2);
            let path = file(
                &format!("surround-{channels}.opus"),
                &ogg_opus(channels, &written, 0),
            );
            let decoded: Vec<f32> = OpusSource::open(&path).unwrap().collect();
            assert_eq!(decoded.len(), written.len(), "{channels} channels");
            // Each output channel holds the input channel WAV order names:
            // the tones differ in level, so their loudness tells them apart.
            for (out, from) in order.iter().enumerate() {
                let ratio = rms(&decoded, channels, out) / rms(&written, channels, *from);
                assert!(
                    (0.8..1.2).contains(&ratio),
                    "{channels}: channel {out} {ratio}"
                );
            }
        }
    }

    #[test]
    fn a_seek_lands_on_its_sample() {
        let written = tones(2, RATE as usize * 3);
        let path = file("seek.opus", &ogg_opus(2, &written, 0));
        let whole: Vec<f32> = OpusSource::open(&path).unwrap().collect();
        for at in [0.0, 0.004, 0.3, 1.234_5, 2.99] {
            let mut source = OpusSource::open(&path).unwrap();
            // Read some first, as playback does before a seek.
            source.by_ref().take(5_000).for_each(drop);
            source.try_seek(Duration::from_secs_f64(at)).unwrap();
            let after: Vec<f32> = source.collect();
            let offset = (at * f64::from(RATE)) as usize * 2;
            assert_eq!(after.len(), whole.len() - offset, "at {at}");
            let worst = after
                .iter()
                .zip(&whole[offset..])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 1e-3, "at {at}: {worst}");
        }
        // A seek past the end ends the source.
        let mut source = OpusSource::open(&path).unwrap();
        source.try_seek(Duration::from_secs(10)).unwrap();
        assert_eq!(source.count(), 0);
    }

    #[test]
    fn a_damaged_file_ends_or_is_refused_and_never_panics() {
        let bytes = ogg_opus(2, &tones(2, RATE as usize), 0);
        // Cut short: what is there plays, then the source ends.
        let cut = file("cut.opus", &bytes[..bytes.len() * 2 / 3]);
        let decoded = OpusSource::open(&cut).unwrap().count();
        assert!(decoded > 0 && decoded < RATE as usize * 2, "{decoded}");
        // Bytes changed all over: refused or ended, as long as nothing panics.
        for step in [7, 13, 101] {
            let mut damaged = bytes.clone();
            for index in (200..damaged.len()).step_by(step) {
                damaged[index] ^= 0x5A;
            }
            let path = file(&format!("damaged-{step}.opus"), &damaged);
            if let Ok(source) = OpusSource::open(&path) {
                let _ = source.count();
            }
        }
        // The headers alone: no audio.
        let head_only = file("head.opus", &bytes[..200.min(bytes.len())]);
        if let Ok(source) = OpusSource::open(&head_only) {
            assert_eq!(source.count(), 0);
        }
    }

    #[test]
    fn only_an_ogg_opus_file_is_taken_for_one() {
        assert!(!is_ogg_opus(&file("empty.opus", b"")));
        assert!(!is_ogg_opus(&file(
            "vorbis.ogg",
            b"OggS\0\x02\0\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\x01\x1e\x01vorbis"
        )));
        let mut opus = ogg_opus(1, &tones(1, 960), 0);
        assert!(is_ogg_opus(&file("real.opus", &opus)));
        opus[0] = b'X';
        assert!(!is_ogg_opus(&file("broken.opus", &opus)));
    }

    #[test]
    fn the_waveform_of_an_opus_file_is_drawn() {
        let path = file("wave.opus", &ogg_opus(2, &tones(2, RATE as usize * 2), 0));
        let wave = crate::waveform(&path).unwrap();
        assert!(!wave.is_empty());
        assert!(wave.iter().any(|v| *v > 0));
    }
}
