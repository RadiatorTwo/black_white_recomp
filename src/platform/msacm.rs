//! MSACM32: the audio codecs. LHaudiodllR asks for one format only: Microsoft ADPCM to 16-bit
//! PCM (59 sounds of the high mountains, `Audio\SFX\Atmos\high.sad`; its MPEG it decodes
//! itself), a whole sound in one call.

use super::{Import, arg, log, mem};
use crate::rt::Cpu;
use std::sync::Mutex;

const WAVE_FORMAT_ADPCM: u16 = 2;
const MMSYSERR_INVALHANDLE: u32 = 5;
const ACMERR_NOTPOSSIBLE: u32 = 512;
const STREAMHEADER_DONE: u32 = 0x1_0000;
const STREAMHEADER_PREPARED: u32 = 0x2_0000;

/// What an ADPCM sound's WAVEFORMATEX and the fields after it say.
#[derive(Clone, Debug, PartialEq)]
struct Adpcm {
    channels: usize,
    /// bytes a block
    block: usize,
    /// the predictors' pairs of factors
    coefs: Vec<(i32, i32)>,
}

impl Adpcm {
    /// Decode whole blocks (the last may be short).
    fn decode(&self, data: &[u8]) -> Vec<i16> {
        const ADAPT: [i32; 16] = [230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230];
        let n = self.channels;
        let mut out = Vec::with_capacity(data.len() * 2);
        for b in data.chunks(self.block) {
            if b.len() < 7 * n {
                break;
            }
            let word = |k: usize| i16::from_le_bytes([b[n + 2 * k], b[n + 2 * k + 1]]) as i32;
            // per channel: predictor, step, the last sample and the one before
            let mut ch: Vec<_> = (0..n)
                .map(|k| (self.coefs.get(b[k] as usize).copied().unwrap_or((256, 0)), word(k), word(n + k), word(2 * n + k)))
                .collect();
            out.extend(ch.iter().map(|c| c.3 as i16));
            out.extend(ch.iter().map(|c| c.2 as i16));
            for (k, nibble) in b[7 * n..].iter().flat_map(|&x| [x >> 4, x & 15]).enumerate() {
                let (coef, delta, s1, s2) = &mut ch[k % n];
                let signed = if nibble >= 8 { nibble as i32 - 16 } else { nibble as i32 };
                let s = (((*s1 * coef.0 + *s2 * coef.1) >> 8) + signed * *delta).clamp(-32768, 32767);
                out.push(s as i16);
                *delta = ((ADAPT[nibble as usize] * *delta) >> 8).max(16);
                (*s1, *s2) = (s, *s1);
            }
        }
        out
    }
}

/// The open streams; a handle is its number + 1.
static STREAMS: Mutex<Vec<Option<Adpcm>>> = Mutex::new(Vec::new());

/// acmStreamOpen(stream*, driver, source format, destination format, filter, callback,
/// instance, flags)
fn stream_open(c: &mut Cpu) -> u32 {
    let (out, src, dst) = (arg(c, 0), arg(c, 2), arg(c, 3));
    let m = mem();
    let channels = m.rd16(src + 2);
    let same = channels == m.rd16(dst + 2) && m.rd32(src + 4) == m.rd32(dst + 4);
    if m.rd16(src) != WAVE_FORMAT_ADPCM || m.rd16(src + 14) != 4 || m.rd16(dst) != 1 || m.rd16(dst + 14) != 16 || !same || !matches!(channels, 1 | 2) {
        log!("warn: acmStreamOpen: format {:#x} to {:#x} not supported", m.rd16(src), m.rd16(dst));
        return ACMERR_NOTPOSSIBLE;
    }
    // after WAVEFORMATEX (18 bytes): samples a block, number of factor pairs, the pairs
    let coefs = (0..m.rd16(src + 20) as u32).map(|k| (m.rd16(src + 22 + 4 * k) as i16 as i32, m.rd16(src + 24 + 4 * k) as i16 as i32)).collect();
    let s = Adpcm { channels: channels as usize, block: (m.rd16(src + 12) as usize).max(1), coefs };
    if out != 0 {
        let mut list = STREAMS.lock().unwrap();
        let k = list.iter().position(Option::is_none).unwrap_or(list.len());
        if k == list.len() {
            list.push(None);
        }
        list[k] = Some(s);
        m.wr32(out, k as u32 + 1);
    }
    0
}

fn stream_close(c: &mut Cpu) -> u32 {
    let h = arg(c, 0).wrapping_sub(1) as usize;
    match STREAMS.lock().unwrap().get_mut(h).and_then(Option::take) {
        Some(_) => 0,
        None => MMSYSERR_INVALHANDLE,
    }
}

/// acmStreamPrepareHeader(stream, ACMSTREAMHEADER*, 0)
fn stream_prepare(c: &mut Cpu) -> u32 {
    mem().wr32(arg(c, 1) + 4, STREAMHEADER_PREPARED);
    0
}

/// acmStreamConvert(stream, ACMSTREAMHEADER*, flags): source at +0xc, its length +0x10, used
/// +0x14; destination +0x1c, its length +0x20, used +0x24.
fn stream_convert(c: &mut Cpu) -> u32 {
    let (h, hdr) = (arg(c, 0).wrapping_sub(1) as usize, arg(c, 1));
    let Some(s) = STREAMS.lock().unwrap().get(h).cloned().flatten() else { return MMSYSERR_INVALHANDLE };
    let m = mem();
    let len = m.rd32(hdr + 0x10);
    let pcm = s.decode(m.slice(m.rd32(hdr + 0xc), len as usize));
    let n = (pcm.len() * 2).min(m.rd32(hdr + 0x20) as usize) / 2;
    let to = m.slice(m.rd32(hdr + 0x1c), n * 2);
    for (b, s) in to.chunks_exact_mut(2).zip(&pcm) {
        b.copy_from_slice(&s.to_le_bytes());
    }
    m.wr32(hdr + 0x14, len);
    m.wr32(hdr + 0x24, n as u32 * 2);
    m.wr32(hdr + 4, STREAMHEADER_PREPARED | STREAMHEADER_DONE);
    0
}

pub const IMPORTS: &[Import] = &[
    ("acmStreamOpen", 8, stream_open),
    ("acmStreamClose", 2, stream_close),
    ("acmStreamPrepareHeader", 3, stream_prepare),
    ("acmStreamConvert", 3, stream_convert),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adpcm_blocks() {
        let coefs = vec![(256, 0), (512, -256)];
        let mono = Adpcm { channels: 1, block: 9, coefs: coefs.clone() };
        // predictor 0, step 16, samples 100 and (before) 50; nibbles 1, -1, 7, -8
        let b = [0, 16, 0, 100, 0, 50, 0, 0x1f, 0x78];
        // 100+16; 116-16; step stays 16: 100+7*16; step 16*614>>8 = 38: 212-8*38
        assert_eq!(mono.decode(&b), [50, 100, 116, 100, 212, -92]);
        // a second block starts afresh
        assert_eq!(mono.decode(&[b, b].concat())[6..8], [50, 100]);
        // stereo: left and right in turn; predictor 1 goes on in a straight line
        let stereo = Adpcm { channels: 2, block: 15, coefs };
        let b = [1, 0, 16, 0, 16, 0, 20, 0, 5, 0, 10, 0, 5, 0, 0x00];
        assert_eq!(stereo.decode(&b), [10, 5, 20, 5, 30, 5]);
    }
}
