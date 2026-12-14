// G.711 μ-law (PCMU) and A-law (PCMA) codec implementations

/// Codec type identifier matching SDP payload types
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecType {
    /// G.711 μ-law (PCMU) — payload type 0
    PCMU = 0,
    /// G.711 A-law (PCMA) — payload type 8
    PCMA = 8,
}

impl CodecType {
    pub fn from_payload_type(pt: u8) -> Option<Self> {
        match pt {
            0 => Some(Self::PCMU),
            8 => Some(Self::PCMA),
            _ => None,
        }
    }

    pub fn payload_type(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::PCMU => "PCMU",
            Self::PCMA => "PCMA",
        }
    }

    #[allow(dead_code)]
    pub fn clock_rate(self) -> u32 {
        8000
    }

    /// Samples per frame at 20ms ptime
    pub fn samples_per_frame(self) -> usize {
        160
    }
}

// ─── PCMU (μ-law) ─────────────────────────────────────────

const MULAW_BIAS: i32 = 0x84;
const MULAW_CLIP: i32 = 32635;

/// Encode a 16-bit linear PCM sample to μ-law
pub fn linear_to_ulaw(sample: i16) -> u8 {
    // Get the sign and magnitude
    let sign: i32;
    let mut pcm_val = sample as i32;

    if pcm_val < 0 {
        pcm_val = -pcm_val;
        sign = 0x80;
    } else {
        sign = 0;
    }

    if pcm_val > MULAW_CLIP {
        pcm_val = MULAW_CLIP;
    }

    pcm_val += MULAW_BIAS;

    // Find the segment (exponent)
    let mut exponent: i32 = 7;
    let mut mask = 0x4000;
    while exponent > 0 {
        if pcm_val & mask != 0 {
            break;
        }
        exponent -= 1;
        mask >>= 1;
    }

    // Get the mantissa
    let mantissa = (pcm_val >> (exponent + 3)) & 0x0F;

    // Combine and complement
    let ulaw_byte = (sign | (exponent << 4) | mantissa) as u8;
    !ulaw_byte
}

/// Decode a μ-law byte to 16-bit linear PCM
pub fn ulaw_to_linear(ulaw_byte: u8) -> i16 {
    let ulaw = !ulaw_byte;
    let sign = ulaw & 0x80;
    let exponent = ((ulaw >> 4) & 0x07) as i32;
    let mantissa = (ulaw & 0x0F) as i32;

    let mut sample = ((mantissa << 3) + MULAW_BIAS) << exponent;
    sample -= MULAW_BIAS;

    if sign != 0 {
        -sample as i16
    } else {
        sample as i16
    }
}

// ─── PCMA (A-law) ─────────────────────────────────────────

/// Encode a 16-bit linear PCM sample to A-law
pub fn linear_to_alaw(sample: i16) -> u8 {
    let sign: i32;
    let mut pcm_val = sample as i32;

    if pcm_val < 0 {
        pcm_val = -pcm_val - 1;
        sign = 0x55;
    } else {
        sign = 0xD5;
    }

    let mut exponent: i32;
    let mantissa: i32;

    if pcm_val < 256 {
        exponent = 0;
        mantissa = pcm_val >> 4;
    } else {
        exponent = 1;
        let mut val = pcm_val >> 5;
        while val > 0x0F {
            val >>= 1;
            exponent += 1;
        }
        // Keep only the four quantization bits for the selected segment.
        // Using `val` directly would retain the segment's leading bit and
        // significantly distort most samples outside the first segment.
        mantissa = (pcm_val >> (exponent + 3)) & 0x0F;
    }

    let alaw_byte = ((exponent << 4) | mantissa) as u8;
    alaw_byte ^ sign as u8
}

/// Decode an A-law byte to 16-bit linear PCM
pub fn alaw_to_linear(alaw_byte: u8) -> i16 {
    let alaw = alaw_byte ^ 0x55;
    let sign = alaw & 0x80;
    let exponent = ((alaw >> 4) & 0x07) as i32;
    let mantissa = (alaw & 0x0F) as i32;

    let sample = if exponent == 0 {
        (mantissa << 4) + 8
    } else {
        ((mantissa << 4) + 0x108) << (exponent - 1)
    };

    if sign != 0 {
        sample as i16
    } else {
        -(sample as i16)
    }
}

// ─── Encoder / Decoder wrappers ───────────────────────────

/// Encode 16-bit PCM samples into a caller-provided G.711 buffer.
///
/// Returns the number of bytes written. The output buffer may be larger than
/// the PCM input, but must have room for at least one byte per sample.
pub fn encode_into(codec: CodecType, pcm: &[i16], output: &mut [u8]) -> usize {
    assert!(
        output.len() >= pcm.len(),
        "G.711 output buffer too small: need {}, got {}",
        pcm.len(),
        output.len()
    );

    let output = &mut output[..pcm.len()];
    match codec {
        CodecType::PCMU => output
            .iter_mut()
            .zip(pcm)
            .for_each(|(byte, &sample)| *byte = linear_to_ulaw(sample)),
        CodecType::PCMA => output
            .iter_mut()
            .zip(pcm)
            .for_each(|(byte, &sample)| *byte = linear_to_alaw(sample)),
    }

    output.len()
}

/// Decode G.711 bytes into a caller-provided 16-bit PCM buffer.
///
/// Returns the number of samples written. G.711 carries exactly one PCM
/// sample per payload byte, so `output` must be at least as long as `data`.
pub fn decode_into(codec: CodecType, data: &[u8], output: &mut [i16]) -> usize {
    assert!(
        output.len() >= data.len(),
        "G.711 PCM output buffer too small: need {}, got {}",
        data.len(),
        output.len()
    );

    let output = &mut output[..data.len()];
    match codec {
        CodecType::PCMU => output
            .iter_mut()
            .zip(data)
            .for_each(|(sample, &byte)| *sample = ulaw_to_linear(byte)),
        CodecType::PCMA => output
            .iter_mut()
            .zip(data)
            .for_each(|(sample, &byte)| *sample = alaw_to_linear(byte)),
    }

    output.len()
}

/// Allocate a convenience result and delegate to the canonical decode path.
#[allow(dead_code)]
pub fn decode(codec: CodecType, data: &[u8]) -> Vec<i16> {
    let mut output = vec![0; data.len()];
    let written = decode_into(codec, data, &mut output);
    debug_assert_eq!(written, output.len());
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_linear_to_alaw(sample: i16) -> u8 {
        let (magnitude, mask) = if sample < 0 {
            (-(sample as i32) - 1, 0x55)
        } else {
            (sample as i32, 0xD5)
        };

        let segment = match magnitude {
            0x0000..=0x00FF => 0,
            0x0100..=0x01FF => 1,
            0x0200..=0x03FF => 2,
            0x0400..=0x07FF => 3,
            0x0800..=0x0FFF => 4,
            0x1000..=0x1FFF => 5,
            0x2000..=0x3FFF => 6,
            _ => 7,
        };
        let mantissa = if segment == 0 {
            magnitude >> 4
        } else {
            magnitude >> (segment + 3)
        } & 0x0F;

        (((segment << 4) | mantissa) as u8) ^ mask
    }

    #[test]
    fn ulaw_matches_reference_vectors() {
        let vectors = [
            (-32768, 0x00),
            (-16384, 0x0F),
            (-1000, 0x4E),
            (-100, 0x72),
            (-4, 0x7E),
            (-1, 0x7F),
            (0, 0xFF),
            (1, 0xFF),
            (4, 0xFE),
            (100, 0xF2),
            (1000, 0xCE),
            (16384, 0x8F),
            (32767, 0x80),
        ];

        for (sample, expected) in vectors {
            assert_eq!(
                linear_to_ulaw(sample),
                expected,
                "unexpected PCMU code for sample {sample}"
            );
        }
    }

    #[test]
    fn alaw_matches_reference_vectors() {
        let vectors = [
            (-32768, 0x2A),
            (-16384, 0x3A),
            (-4096, 0x1A),
            (-1000, 0x7A),
            (-256, 0x5A),
            (-1, 0x55),
            (0, 0xD5),
            (1, 0xD5),
            (255, 0xDA),
            (1000, 0xFA),
            (4096, 0x85),
            (16384, 0xA5),
            (32767, 0xAA),
        ];

        for (sample, expected) in vectors {
            assert_eq!(
                linear_to_alaw(sample),
                expected,
                "unexpected PCMA code for sample {sample}"
            );
        }
    }

    #[test]
    fn alaw_segment_boundaries_are_bit_exact_for_both_polarities() {
        let vectors = [
            (255, 0xDA),
            (256, 0xC5),
            (511, 0xCA),
            (512, 0xF5),
            (1023, 0xFA),
            (1024, 0xE5),
            (2047, 0xEA),
            (2048, 0x95),
            (4095, 0x9A),
            (4096, 0x85),
            (8191, 0x8A),
            (8192, 0xB5),
            (16383, 0xBA),
            (16384, 0xA5),
            (-256, 0x5A),
            (-257, 0x45),
            (-512, 0x4A),
            (-513, 0x75),
            (-1024, 0x7A),
            (-1025, 0x65),
            (-2048, 0x6A),
            (-2049, 0x15),
            (-4096, 0x1A),
            (-4097, 0x05),
            (-8192, 0x0A),
            (-8193, 0x35),
            (-16384, 0x3A),
            (-16385, 0x25),
        ];

        for (sample, expected) in vectors {
            assert_eq!(
                linear_to_alaw(sample),
                expected,
                "unexpected PCMA code at segment boundary {sample}"
            );
        }
    }

    #[test]
    fn alaw_matches_reference_for_every_pcm_value() {
        for sample in i16::MIN as i32..=i16::MAX as i32 {
            let sample = sample as i16;
            assert_eq!(
                linear_to_alaw(sample),
                reference_linear_to_alaw(sample),
                "unexpected PCMA code for sample {sample}"
            );
        }
    }

    #[test]
    fn ulaw_roundtrip() {
        for sample in [-32768i16, -1000, -100, -1, 0, 1, 100, 1000, 32767] {
            let encoded = linear_to_ulaw(sample);
            let decoded = ulaw_to_linear(encoded);
            // G.711 is lossy, but should be within ~50 for small values
            let diff = (sample as i32 - decoded as i32).abs();
            assert!(
                diff < 1000,
                "ulaw roundtrip diff too large: {sample} -> {decoded} (diff {diff})"
            );
        }
    }

    #[test]
    fn alaw_roundtrip() {
        for sample in [-32768i16, -1000, -100, -1, 0, 1, 100, 1000, 32767] {
            let encoded = linear_to_alaw(sample);
            let decoded = alaw_to_linear(encoded);
            let diff = (sample as i32 - decoded as i32).abs();
            assert!(
                diff < 1000,
                "alaw roundtrip diff too large: {sample} -> {decoded} (diff {diff})"
            );
        }
    }

    #[test]
    fn silence_encodes_correctly() {
        let silence = [0i16; 160];
        let mut ulaw = [0u8; 160];
        let written = encode_into(CodecType::PCMU, &silence, &mut ulaw);
        assert_eq!(written, 160);
        // μ-law silence is 0xFF
        assert!(ulaw.iter().all(|&b| b == 0xFF || b == 0x7F));
    }

    #[test]
    fn encode_into_writes_expected_bytes_and_preserves_tail() {
        let pcm = [-32768, -1000, -1, 0, 1, 1000, 32767];

        for codec in [CodecType::PCMU, CodecType::PCMA] {
            let expected: Vec<u8> = pcm
                .iter()
                .map(|&sample| match codec {
                    CodecType::PCMU => linear_to_ulaw(sample),
                    CodecType::PCMA => linear_to_alaw(sample),
                })
                .collect();
            let mut output = [0xCC; 9];

            let written = encode_into(codec, &pcm, &mut output);

            assert_eq!(written, pcm.len());
            assert_eq!(&output[..written], expected);
            assert_eq!(&output[written..], &[0xCC, 0xCC]);
        }
    }

    #[test]
    #[should_panic(expected = "G.711 output buffer too small")]
    fn encode_into_rejects_a_short_output_buffer() {
        encode_into(CodecType::PCMA, &[0, 1], &mut [0; 1]);
    }

    #[test]
    fn decode_into_pcmu_is_bit_exact_and_preserves_tail() {
        let encoded = [0x00, 0x4E, 0x72, 0x7E, 0x7F, 0xFF, 0xFE, 0xF2, 0xCE, 0x80];
        let expected = [-32124, -988, -104, -8, 0, 0, 8, 104, 988, 32124];
        let mut output = [12_345; 12];

        let written = decode_into(CodecType::PCMU, &encoded, &mut output);

        assert_eq!(written, encoded.len());
        assert_eq!(&output[..written], &expected);
        assert_eq!(&output[written..], &[12_345, 12_345]);
        assert_eq!(decode(CodecType::PCMU, &encoded), expected);
    }

    #[test]
    fn decode_into_pcma_is_bit_exact_and_preserves_tail() {
        let encoded = [0x2A, 0x7A, 0x45, 0x55, 0xD5, 0xC5, 0xFA, 0xAA];
        let expected = [-32256, -1008, -264, -8, 8, 264, 1008, 32256];
        let mut output = [12_345; 10];

        let written = decode_into(CodecType::PCMA, &encoded, &mut output);

        assert_eq!(written, encoded.len());
        assert_eq!(&output[..written], &expected);
        assert_eq!(&output[written..], &[12_345, 12_345]);
        assert_eq!(decode(CodecType::PCMA, &encoded), expected);
    }

    #[test]
    #[should_panic(expected = "G.711 PCM output buffer too small")]
    fn decode_into_rejects_a_short_output_buffer() {
        decode_into(CodecType::PCMU, &[0xFF, 0xFF], &mut [0; 1]);
    }
}
