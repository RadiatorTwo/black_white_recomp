//! Sound: DirectSound buffers and PlaySoundA, mixed into one output stream (cpal).
//!
//! Sample data stays in guest memory (the game writes it through `Lock`); the mixer reads it
//! from the audio thread. Play positions advance in real time with the output, so the music,
//! which the game streams into a looping buffer behind the play cursor, keeps going. Without
//! an audio device a timer thread advances them instead. A stream of host samples (`stream_*`)
//! carries the videos' sound, and `cd_*` the CD's music tracks (`cdaudio.rs`).

use super::{Import, ResId, alloc, arg, com_new, cstr, free, guest_call, host_path, log, mem, new_cstr, resource};
use crate::rt::Cpu;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

const OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const DSERR_INVALIDPARAM: u32 = 0x8007_0057;

const DSBCAPS_PRIMARYBUFFER: u32 = 1;
const DSBCAPS_CTRL3D: u32 = 0x10;

#[derive(Clone, Copy)]
struct Format {
    rate: u32,
    channels: u32,
    bits: u32,
}

impl Format {
    fn block(&self) -> u32 {
        self.channels * self.bits / 8
    }

    fn read(p: u32) -> Format {
        let m = mem();
        Format { channels: (m.rd16(p + 2) as u32).max(1), rate: m.rd32(p + 4).max(1), bits: if m.rd16(p + 14) == 8 { 8 } else { 16 } }
    }

    fn write(&self, p: u32) {
        let m = mem();
        m.wr16(p, 1); // PCM
        m.wr16(p + 2, self.channels as u16);
        m.wr32(p + 4, self.rate);
        m.wr32(p + 8, self.rate * self.block());
        m.wr16(p + 12, self.block() as u16);
        m.wr16(p + 14, self.bits as u16);
        m.wr16(p + 16, 0);
    }
}

/// A DirectSound buffer, or the PlaySoundA sound.
#[derive(Clone)]
struct Voice {
    data: u32,
    bytes: u32,
    fmt: Format,
    /// SetFrequency (0: the format's rate)
    freq: u32,
    /// position in frames
    pos: f64,
    playing: bool,
    looping: bool,
    /// hundredths of a dB
    volume: i32,
    pan: i32,
    primary: bool,
    refs: u32,
    /// a buffer made with DSBCAPS_CTRL3D: placed relative to the listener
    d3: Option<Sound3d>,
}

/// An IDirectSound3DBuffer's settings (DS3DBUFFER without velocity and cones, which are
/// kept but not heard).
#[derive(Clone, Copy)]
struct Sound3d {
    pos: [f32; 3],
    min: f32,
    max: f32,
    /// DS3DMODE_NORMAL 0, HEADRELATIVE 1, DISABLE 2
    mode: u32,
    /// the rest of DS3DBUFFER as the game set it: velocity, cone angles, orientation, volume
    rest: [u32; 9],
}

impl Default for Sound3d {
    fn default() -> Self {
        Sound3d { pos: [0.0; 3], min: 1.0, max: 1e9, mode: 0, rest: [0, 0, 0, 360, 360, 0, 0, 1f32.to_bits(), 0] }
    }
}

/// The IDirectSound3DListener's settings (DS3DLISTENER).
#[derive(Clone, Copy)]
struct Listener {
    pos: [f32; 3],
    vel: [f32; 3],
    front: [f32; 3],
    top: [f32; 3],
    distance: f32,
    rolloff: f32,
    doppler: f32,
}

const LISTENER: Listener =
    Listener { pos: [0.0; 3], vel: [0.0; 3], front: [0.0, 0.0, 1.0], top: [0.0, 1.0, 0.0], distance: 1.0, rolloff: 1.0, doppler: 1.0 };

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

impl Sound3d {
    /// Left and right gain of a sound here for `l` (DirectSound's rolloff: full within the
    /// minimum distance, then min / (min + rolloff * (d - min)), no change beyond the maximum;
    /// left/right from the side the sound is on).
    fn gains(&self, l: &Listener) -> (f32, f32) {
        if self.mode == 2 {
            return (1.0, 1.0);
        }
        // the sound in the listener's frame (DirectSound is left-handed: right = top x front)
        let rel = if self.mode == 1 {
            self.pos
        } else {
            let d = sub(self.pos, l.pos);
            let unit = |v: [f32; 3], or: [f32; 3]| {
                let n = dot(v, v).sqrt();
                if n > 1e-6 { v.map(|x| x / n) } else { or }
            };
            let (front, top) = (unit(l.front, [0.0, 0.0, 1.0]), unit(l.top, [0.0, 1.0, 0.0]));
            let right = unit(cross(top, front), [1.0, 0.0, 0.0]);
            [dot(d, right), dot(d, top), dot(d, front)]
        };
        let dist = dot(rel, rel).sqrt() * l.distance.max(0.0);
        let min = (self.min * l.distance.max(0.0)).max(1e-6);
        let d = dist.min(self.max * l.distance.max(0.0)).max(min);
        let gain = min / (min + l.rolloff.max(0.0) * (d - min));
        let side = if dist > 1e-6 { (rel[0] * l.distance.max(0.0) / dist).clamp(-1.0, 1.0) } else { 0.0 };
        // full on the sound's side, down to a quarter on the other
        let far = |s: f32| 1.0 - 0.75 * s.max(0.0);
        (gain * far(side), gain * far(-side))
    }
}

impl Voice {
    fn frames(&self) -> u32 {
        self.bytes / self.fmt.block().max(1)
    }

    /// Play and write cursor in bytes.
    fn cursors(&self, out_rate: u32) -> (u32, u32) {
        if self.bytes == 0 {
            return (0, 0);
        }
        let block = self.fmt.block();
        let play = (self.pos as u32).min(self.frames().saturating_sub(1)) * block;
        // the write cursor is where data must already be: a little ahead of the play cursor
        let ahead = (self.rate() as u64 * 20 / 1000).max(out_rate as u64 / 100) as u32 * block;
        (play, if self.playing { (play + ahead) % self.bytes } else { play })
    }

    fn rate(&self) -> u32 {
        if self.freq == 0 { self.fmt.rate } else { self.freq }
    }

    /// The sample of channel `ch` at frame `i`, -1..1.
    fn sample(&self, i: u32, ch: u32) -> f32 {
        let ch = ch.min(self.fmt.channels - 1);
        let a = self.data + i * self.fmt.block() + ch * self.fmt.bits / 8;
        let m = mem();
        if self.fmt.bits == 8 { (m.rd8(a) as f32 - 128.0) / 128.0 } else { m.rd16(a) as i16 as f32 / 32768.0 }
    }

    /// Mix into interleaved stereo frames at `out_rate`, advancing the position.
    fn mix(&mut self, out: &mut [[f32; 2]], out_rate: u32, listener: &Listener) {
        let frames = self.frames();
        if !self.playing || self.primary || frames == 0 {
            return;
        }
        let gain = 10f32.powf(self.volume.clamp(-10000, 0) as f32 / 2000.0);
        let (l3, r3) = self.d3.map_or((1.0, 1.0), |s| s.gains(listener));
        let (mut gl, mut gr) = (gain * l3, gain * r3);
        if self.pan > 0 {
            gl *= 10f32.powf(-self.pan.min(10000) as f32 / 2000.0);
        } else if self.pan < 0 {
            gr *= 10f32.powf(self.pan.max(-10000) as f32 / 2000.0);
        }
        let step = self.rate() as f64 / out_rate as f64;
        for o in out.iter_mut() {
            let i = self.pos as u32;
            let frac = (self.pos - i as f64) as f32;
            let next = if i + 1 < frames { i + 1 } else if self.looping { 0 } else { i };
            for (ch, g) in [(0, gl), (1, gr)] {
                let (a, b) = (self.sample(i, ch), self.sample(next, ch));
                o[ch as usize] += (a + (b - a) * frac) * g;
            }
            self.pos += step;
            if self.pos >= frames as f64 {
                if self.looping {
                    self.pos -= frames as f64;
                } else {
                    self.playing = false;
                    self.pos = 0.0;
                    break;
                }
            }
        }
    }
}

struct Mixer {
    voices: BTreeMap<u32, Voice>,
    /// sample data blocks and how many buffers (duplicates included) use each
    data_refs: BTreeMap<u32, u32>,
    /// the PlaySoundA sound
    wave: Option<Voice>,
    /// a video's sound
    stream: Option<Stream>,
    /// CD audio, and its volume (0...1, the mixer's CD volume control)
    cd: Option<Cd>,
    cd_gain: f32,
    out_rate: u32,
    started: bool,
    listener: Listener,
}

static MIX: Mutex<Mixer> =
    Mutex::new(Mixer { voices: BTreeMap::new(), data_refs: BTreeMap::new(), wave: None, stream: None, cd: None, cd_gain: 1.0, out_rate: 44100, started: false, listener: LISTENER });

/// Samples the host gives (a video's sound), played once.
struct Stream {
    queue: VecDeque<[f32; 2]>,
    rate: u32,
    /// position between the first two queued frames
    frac: f64,
    /// frames taken from the queue
    played: u64,
    gain: f32,
    paused: bool,
}

impl Stream {
    fn mix(&mut self, out: &mut [[f32; 2]], out_rate: u32) {
        if self.paused {
            return;
        }
        let step = self.rate as f64 / out_rate as f64;
        for o in out.iter_mut() {
            let (Some(a), b) = (self.queue.front().copied(), self.queue.get(1).copied()) else { break };
            let b = b.unwrap_or(a);
            let f = self.frac as f32;
            o[0] += (a[0] + (b[0] - a[0]) * f) * self.gain;
            o[1] += (a[1] + (b[1] - a[1]) * f) * self.gain;
            self.frac += step;
            while self.frac >= 1.0 && !self.queue.is_empty() {
                self.frac -= 1.0;
                self.queue.pop_front();
                self.played += 1;
            }
        }
    }
}

/// CD audio being played: 44.1 kHz 16-bit stereo, interleaved.
struct Cd {
    samples: std::sync::Arc<Vec<i16>>,
    /// position in frames
    pos: f64,
    paused: bool,
}

impl Cd {
    fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    fn mix(&mut self, out: &mut [[f32; 2]], out_rate: u32, gain: f32) {
        let n = self.frames();
        if self.paused || n == 0 {
            return;
        }
        let step = 44100.0 / out_rate as f64;
        let s = |i: usize, ch: usize| self.samples[2 * i.min(n - 1) + ch] as f32 / 32768.0;
        for o in out.iter_mut() {
            let i = self.pos as usize;
            if i >= n {
                break;
            }
            let f = (self.pos - i as f64) as f32;
            for (ch, o) in o.iter_mut().enumerate() {
                let (a, b) = (s(i, ch), s(i + 1, ch));
                *o += (a + (b - a) * f) * gain;
            }
            self.pos += step;
        }
    }
}

/// Play CD audio samples (replaces what plays).
pub fn cd_play(samples: std::sync::Arc<Vec<i16>>) {
    mixer().cd = Some(Cd { samples, pos: 0.0, paused: false });
}

pub fn cd_pause(paused: bool) {
    if let Some(c) = &mut mixer().cd {
        c.paused = paused;
    }
}

/// The CD audio's volume, 0...1.
pub fn cd_volume(v: f32) {
    mixer().cd_gain = v.clamp(0.0, 1.0);
}

pub fn cd_stop() {
    mixer().cd = None;
}

/// The CD audio's position and length in frames, and whether it is paused; None when nothing
/// plays.
pub fn cd_state() -> Option<(usize, usize, bool)> {
    mixer().cd.as_ref().map(|c| ((c.pos as usize).min(c.frames()), c.frames(), c.paused))
}

/// Start a stream of host samples at `rate` (replaces one playing).
pub fn stream_start(rate: u32) {
    mixer().stream = Some(Stream { queue: VecDeque::new(), rate: rate.max(1), frac: 0.0, played: 0, gain: 1.0, paused: false });
}

/// Queue samples for the stream.
pub fn stream_push(frames: &[[f32; 2]]) {
    if let Some(s) = &mut mixer().stream {
        s.queue.extend(frames);
    }
}

/// Frames queued and not played yet, and frames played since the start.
pub fn stream_state() -> (usize, u64) {
    mixer().stream.as_ref().map_or((0, 0), |s| (s.queue.len(), s.played))
}

/// The stream's volume in hundredths of a dB (0 full, -10000 silent).
pub fn stream_volume(v: i32) {
    if let Some(s) = &mut mixer().stream {
        s.gain = 10f32.powf(v.clamp(-10000, 0) as f32 / 2000.0);
    }
}

pub fn stream_pause(paused: bool) {
    if let Some(s) = &mut mixer().stream {
        s.paused = paused;
    }
}

pub fn stream_stop() {
    mixer().stream = None;
}

/// BW_DS_LOG=1: buffers made, and how often the mix clipped (every 5 s).
fn ds_log() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("BW_DS_LOG").is_some())
}

/// BW_DS_RAW=file: the mix as it goes out, 32-bit float stereo at the device's rate.
fn raw_out() -> Option<&'static Mutex<std::fs::File>> {
    static F: std::sync::OnceLock<Option<Mutex<std::fs::File>>> = std::sync::OnceLock::new();
    F.get_or_init(|| std::env::var("BW_DS_RAW").ok().and_then(|p| std::fs::File::create(p).ok()).map(Mutex::new)).as_ref()
}

/// Debug output of a mixed block: clip counts (BW_DS_LOG), the raw file (BW_DS_RAW).
fn debug_out(buf: &[[f32; 2]], rate: u32) {
    if ds_log() {
        static STATS: Mutex<(u64, u64, f32)> = Mutex::new((0, 0, 0.0));
        let mut s = STATS.lock().unwrap_or_else(|e| e.into_inner());
        for f in buf {
            for &x in f {
                s.2 = s.2.max(x.abs());
                if x.abs() > 1.0 {
                    s.1 += 1;
                }
            }
        }
        s.0 += buf.len() as u64;
        if s.0 >= 5 * rate as u64 {
            log!("audio: {} of {} samples clipped, peak {:.2}", s.1, 2 * s.0, s.2);
            *s = (0, 0, 0.0);
        }
    }
    if let Some(f) = raw_out() {
        use std::io::Write;
        let bytes: Vec<u8> = buf.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
        let _ = f.lock().unwrap_or_else(|e| e.into_inner()).write_all(&bytes);
    }
}

fn mixer() -> MutexGuard<'static, Mixer> {
    let mut m = MIX.lock().unwrap_or_else(|e| e.into_inner());
    if !m.started {
        m.started = true;
        // the output thread takes the lock itself: start it without holding it
        drop(m);
        start_output();
        m = MIX.lock().unwrap_or_else(|e| e.into_inner());
    }
    m
}

impl Mixer {
    fn mix(&mut self, out: &mut [[f32; 2]]) {
        out.fill([0.0; 2]);
        let rate = self.out_rate;
        for v in self.voices.values_mut() {
            v.mix(out, rate, &self.listener);
        }
        if let Some(w) = &mut self.wave {
            w.mix(out, rate, &self.listener);
            if !w.playing {
                self.wave = None;
            }
        }
        if let Some(s) = &mut self.stream {
            s.mix(out, rate);
        }
        if let Some(c) = &mut self.cd {
            c.mix(out, rate, self.cd_gain);
        }
    }
}

/// Open the audio device and mix into it; without one, advance the positions in real time.
fn start_output() {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    fn open<T: cpal::SizedSample + cpal::FromSample<f32>>(dev: &cpal::Device, cfg: cpal::StreamConfig) -> Option<cpal::Stream> {
        let ch = cfg.channels as usize;
        let mut buf: Vec<[f32; 2]> = Vec::new();
        let stream = dev
            .build_output_stream(
                cfg,
                move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                    buf.resize(out.len() / ch, [0.0; 2]);
                    let rate = {
                        let mut m = MIX.lock().unwrap_or_else(|e| e.into_inner());
                        m.mix(&mut buf);
                        m.out_rate
                    };
                    debug_out(&buf, rate);
                    for (frame, s) in out.chunks_mut(ch).zip(&buf) {
                        for (k, o) in frame.iter_mut().enumerate() {
                            let v = if k < 2 { s[k] } else { 0.0 };
                            *o = T::from_sample_(v.clamp(-1.0, 1.0));
                        }
                    }
                },
                |e| log!("warn: audio: {e}"),
                None,
            )
            .ok()?;
        stream.play().ok()?;
        Some(stream)
    }
    let host = cpal::default_host();
    let stream = host.default_output_device().and_then(|dev| {
        let sup = dev.default_output_config().ok()?;
        let cfg = sup.config();
        MIX.lock().unwrap_or_else(|e| e.into_inner()).out_rate = cfg.sample_rate;
        log!("audio device: {} Hz {} ch", cfg.sample_rate, cfg.channels);
        match sup.sample_format() {
            cpal::SampleFormat::F32 => open::<f32>(&dev, cfg),
            cpal::SampleFormat::I16 => open::<i16>(&dev, cfg),
            cpal::SampleFormat::U16 => open::<u16>(&dev, cfg),
            cpal::SampleFormat::I32 => open::<i32>(&dev, cfg),
            f => {
                log!("warn: audio: sample format {f:?} not supported");
                None
            }
        }
    });
    match stream {
        // the stream plays as long as it exists: for the whole run
        Some(s) => std::mem::forget(s),
        None => {
            log!("warn: no audio output: sound runs silently");
            MIX.lock().unwrap_or_else(|e| e.into_inner()).out_rate = 44100;
            std::thread::spawn(|| {
                let mut buf = vec![[0.0f32; 2]; 441];
                loop {
                    std::thread::sleep(Duration::from_millis(10));
                    MIX.lock().unwrap_or_else(|e| e.into_inner()).mix(&mut buf);
                }
            });
        }
    }
}

// ---- DirectSound ------------------------------------------------------------------------------

fn direct_sound_create(c: &mut Cpu) -> u32 {
    mem().wr32(arg(c, 1), new_direct_sound());
    OK
}

/// A new IDirectSound (also CoCreateInstance's of CLSID_DirectSound, `misc.rs`: the game's
/// LHaudiodllR makes it that way and calls Initialize).
pub fn new_direct_sound() -> u32 {
    drop(mixer());
    com_new(DSOUND, 0)
}

fn direct_sound_enumerate(c: &mut Cpu) -> u32 {
    let (cb, ctx) = (arg(c, 0), arg(c, 1));
    static NAMES: OnceLock<(u32, u32)> = OnceLock::new();
    let &(desc, module) = NAMES.get_or_init(|| (new_cstr("Primary Sound Driver"), new_cstr("")));
    guest_call(c, cb, &[0, desc, module, ctx]);
    OK
}

fn add_ref(_: &mut Cpu) -> u32 {
    1
}
fn ok(_: &mut Cpu) -> u32 {
    OK
}

fn ds_query_interface(c: &mut Cpu) -> u32 {
    if is_ds_iid(arg(c, 1), IID_IDIRECTSOUND) {
        mem().wr32(arg(c, 2), arg(c, 0));
        return OK;
    }
    let id = mem().rd32(arg(c, 1));
    log!("warn: IDirectSound::QueryInterface({id:#010x}) not supported");
    mem().wr32(arg(c, 2), 0);
    E_NOINTERFACE
}

fn ds_create_sound_buffer(c: &mut Cpu) -> u32 {
    let (desc, out) = (arg(c, 1), arg(c, 2));
    let m = mem();
    let (flags, bytes, wfx) = (m.rd32(desc + 4), m.rd32(desc + 8), m.rd32(desc + 16));
    let primary = flags & DSBCAPS_PRIMARYBUFFER != 0;
    let fmt = if wfx != 0 { Format::read(wfx) } else { Format { rate: 22050, channels: 2, bits: 16 } };
    if !primary && (bytes == 0 || wfx == 0) {
        return DSERR_INVALIDPARAM;
    }
    if ds_log() {
        let tag = if wfx != 0 { m.rd16(wfx) } else { 0 };
        log!("CreateSoundBuffer flags {flags:#x} bytes {bytes} tag {tag} {} Hz {} ch {} bits", fmt.rate, fmt.channels, fmt.bits);
    }
    let data = if primary { 0 } else { alloc(bytes) };
    if !primary && fmt.bits == 8 {
        m.slice(data, bytes as usize).fill(0x80);
    }
    let obj = com_new(BUFFER, 0);
    let mut mx = mixer();
    if data != 0 {
        mx.data_refs.insert(data, 1);
    }
    mx.voices.insert(
        obj,
        Voice {
            data,
            bytes,
            fmt,
            freq: 0,
            pos: 0.0,
            playing: false,
            looping: false,
            volume: 0,
            pan: 0,
            primary,
            refs: 1,
            d3: (flags & DSBCAPS_CTRL3D != 0 && !primary).then(Sound3d::default),
        },
    );
    m.wr32(out, obj);
    OK
}

fn ds_duplicate_sound_buffer(c: &mut Cpu) -> u32 {
    let (orig, out) = (arg(c, 1), arg(c, 2));
    let mut mx = mixer();
    let Some(v) = mx.voices.get(&orig).cloned() else { return DSERR_INVALIDPARAM };
    let obj = com_new(BUFFER, 0);
    *mx.data_refs.entry(v.data).or_default() += 1;
    mx.voices.insert(obj, Voice { pos: 0.0, playing: false, refs: 1, ..v });
    mem().wr32(out, obj);
    OK
}

fn ds_get_caps(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    let m = mem();
    let size = m.rd32(p).clamp(4, 96);
    m.slice(p + 4, size as usize - 4).fill(0);
    m.wr32(p + 4, 0xf | 0xf00); // primary and secondary: mono, stereo, 8 and 16 bits
    m.wr32(p + 8, 100);
    m.wr32(p + 12, 100_000);
    OK
}

fn ds_get_speaker_config(c: &mut Cpu) -> u32 {
    mem().wr32(arg(c, 1), 4); // DSSPEAKER_STEREO
    OK
}

static DSOUND: &[Import] = &[
    ("IDirectSound::QueryInterface", 3, ds_query_interface),
    ("IDirectSound::AddRef", 1, add_ref),
    ("IDirectSound::Release", 1, ok),
    ("IDirectSound::CreateSoundBuffer", 4, ds_create_sound_buffer),
    ("IDirectSound::GetCaps", 2, ds_get_caps),
    ("IDirectSound::DuplicateSoundBuffer", 3, ds_duplicate_sound_buffer),
    ("IDirectSound::SetCooperativeLevel", 3, ok),
    ("IDirectSound::Compact", 1, ok),
    ("IDirectSound::GetSpeakerConfig", 2, ds_get_speaker_config),
    ("IDirectSound::SetSpeakerConfig", 2, ok),
    ("IDirectSound::Initialize", 2, ok),
];

// ---- IDirectSoundBuffer ---------------------------------------------------------------------------

/// Run `f` on the buffer `this` (the first argument); DSERR_INVALIDPARAM if there is none.
fn with_voice(c: &Cpu, f: impl FnOnce(&mut Voice, u32) -> u32) -> u32 {
    let mut mx = mixer();
    let rate = mx.out_rate;
    match mx.voices.get_mut(&arg(c, 0)) {
        Some(v) => f(v, rate),
        None => DSERR_INVALIDPARAM,
    }
}

fn b_add_ref(c: &mut Cpu) -> u32 {
    with_voice(c, |v, _| {
        v.refs += 1;
        v.refs
    })
}

fn b_release(c: &mut Cpu) -> u32 {
    release_voice(arg(c, 0))
}

/// One reference fewer to the buffer `this` (also through its 3D interfaces); freed at 0.
fn release_voice(this: u32) -> u32 {
    let mut mx = mixer();
    let Some(v) = mx.voices.get_mut(&this) else { return 0 };
    v.refs = v.refs.saturating_sub(1);
    let r = v.refs;
    if r == 0 {
        let v = mx.voices.remove(&this).unwrap();
        if let Some(n) = mx.data_refs.get_mut(&v.data) {
            *n -= 1;
            if *n == 0 {
                mx.data_refs.remove(&v.data);
                free(v.data);
            }
        }
    }
    r
}

fn b_get_caps(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_voice(c, |v, _| {
        let m = mem();
        m.wr32(p + 4, if v.primary { DSBCAPS_PRIMARYBUFFER } else { 0xe0 });
        m.wr32(p + 8, v.bytes);
        m.wr32(p + 12, 0);
        m.wr32(p + 16, 0);
        OK
    })
}

fn b_get_current_position(c: &mut Cpu) -> u32 {
    let (pp, wp) = (arg(c, 1), arg(c, 2));
    with_voice(c, |v, rate| {
        let (p, w) = v.cursors(rate);
        if pp != 0 {
            mem().wr32(pp, p);
        }
        if wp != 0 {
            mem().wr32(wp, w);
        }
        OK
    })
}

fn b_get_format(c: &mut Cpu) -> u32 {
    let (p, size, written) = (arg(c, 1), arg(c, 2), arg(c, 3));
    with_voice(c, |v, _| {
        if p != 0 && size >= 16 {
            v.fmt.write(p);
        }
        if written != 0 {
            mem().wr32(written, 18);
        }
        OK
    })
}

fn b_get_volume(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_voice(c, |v, _| {
        mem().wr32(p, v.volume as u32);
        OK
    })
}

fn b_get_pan(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_voice(c, |v, _| {
        mem().wr32(p, v.pan as u32);
        OK
    })
}

fn b_get_frequency(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_voice(c, |v, _| {
        mem().wr32(p, v.rate());
        OK
    })
}

fn b_get_status(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_voice(c, |v, _| {
        mem().wr32(p, if v.playing { 1 | if v.looping { 4 } else { 0 } } else { 0 });
        OK
    })
}

fn b_lock(c: &mut Cpu) -> u32 {
    let (off, bytes, p1, n1, p2, n2, flags) = (arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 4), arg(c, 5), arg(c, 6), arg(c, 7));
    with_voice(c, |v, rate| {
        if v.bytes == 0 {
            return DSERR_INVALIDPARAM;
        }
        let off = if flags & 1 != 0 { v.cursors(rate).1 } else { off % v.bytes };
        let bytes = if flags & 2 != 0 { v.bytes } else { bytes.min(v.bytes) };
        let first = bytes.min(v.bytes - off);
        if ds_log() {
            let t = super::kernel32::ms_since_start();
            let (play, write) = v.cursors(rate);
            log!("Lock {t} off {off} bytes {bytes} play {play} write {write} of {} flags {flags:#x}", v.bytes);
        }
        let m = mem();
        m.wr32(p1, v.data + off);
        m.wr32(n1, first);
        if p2 != 0 {
            m.wr32(p2, if bytes > first { v.data } else { 0 });
        }
        if n2 != 0 {
            m.wr32(n2, bytes - first);
        }
        OK
    })
}

fn b_play(c: &mut Cpu) -> u32 {
    let flags = arg(c, 3);
    with_voice(c, |v, _| {
        v.playing = true;
        v.looping = flags & 1 != 0;
        OK
    })
}

fn b_set_current_position(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_voice(c, |v, _| {
        v.pos = (p / v.fmt.block().max(1)) as f64;
        if v.pos >= v.frames() as f64 {
            v.pos = 0.0;
        }
        OK
    })
}

fn b_set_format(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_voice(c, |v, _| {
        if v.primary && p != 0 {
            v.fmt = Format::read(p);
        }
        OK
    })
}

fn b_set_volume(c: &mut Cpu) -> u32 {
    let x = arg(c, 1) as i32;
    with_voice(c, |v, _| {
        v.volume = x;
        OK
    })
}

fn b_set_pan(c: &mut Cpu) -> u32 {
    let x = arg(c, 1) as i32;
    with_voice(c, |v, _| {
        v.pan = x;
        OK
    })
}

fn b_set_frequency(c: &mut Cpu) -> u32 {
    let x = arg(c, 1);
    with_voice(c, |v, _| {
        v.freq = x;
        OK
    })
}

fn b_stop(c: &mut Cpu) -> u32 {
    with_voice(c, |v, _| {
        v.playing = false;
        OK
    })
}

// IIDs {279afa8x-4981-11ce-a521-0020af0be560}: the first word tells them apart
const IID_IDIRECTSOUND: u32 = 0x279a_fa83;
const IID_LISTENER: u32 = 0x279a_fa84;
const IID_BUFFER: u32 = 0x279a_fa85;
const IID_BUFFER_3D: u32 = 0x279a_fa86;

fn is_ds_iid(p: u32, first: u32) -> bool {
    let m = mem();
    m.rd32(p) == first && m.rd32(p + 4) == 0x11ce_4981 && m.rd32(p + 8) == 0x2000_21a5 && m.rd32(p + 12) == 0x60e5_0baf
}

/// IDirectSoundBuffer::QueryInterface(this, iid, out): the buffer itself, its
/// IDirectSound3DBuffer (a 3D buffer) or the IDirectSound3DListener (the primary buffer). Not
/// EAX's IKsPropertySet: the game then plays without it.
fn b_query_interface(c: &mut Cpu) -> u32 {
    query(arg(c, 0), arg(c, 1), arg(c, 2))
}

/// QueryInterface(iid, out) of the buffer `this`, through any of its interfaces.
fn query(this: u32, iid: u32, out: u32) -> u32 {
    let m = mem();
    let mut mx = mixer();
    let Some(v) = mx.voices.get_mut(&this) else { return DSERR_INVALIDPARAM };
    let obj = if is_ds_iid(iid, IID_BUFFER) {
        this
    } else if is_ds_iid(iid, IID_BUFFER_3D) && v.d3.is_some() {
        interface(BUFFER_3D, this)
    } else if is_ds_iid(iid, IID_LISTENER) && v.primary {
        interface(LISTENER_3D, this)
    } else {
        // IKsPropertySet {31efac30-...} (EAX) is asked for and refused quietly
        if m.rd32(iid) != 0x31ef_ac30 {
            log!(
                "warn: IDirectSoundBuffer::QueryInterface({:#010x}) not supported (primary {}, 3D {}, {} bytes)",
                m.rd32(iid),
                v.primary,
                v.d3.is_some(),
                v.bytes
            );
        }
        m.wr32(out, 0);
        return E_NOINTERFACE;
    };
    v.refs += 1;
    m.wr32(out, obj);
    OK
}

/// A COM object for one of a buffer's other interfaces: its word 1 is the buffer.
fn interface(methods: &'static [Import], buffer: u32) -> u32 {
    let obj = com_new(methods, 4);
    mem().wr32(obj + 4, buffer);
    obj
}

/// The buffer behind a 3D interface `this` (the first argument).
fn owner(c: &Cpu) -> u32 {
    mem().rd32(arg(c, 0) + 4)
}

fn i_add_ref(c: &mut Cpu) -> u32 {
    let b = owner(c);
    let mut mx = mixer();
    mx.voices.get_mut(&b).map_or(0, |v| {
        v.refs += 1;
        v.refs
    })
}

fn i_release(c: &mut Cpu) -> u32 {
    release_voice(owner(c))
}

/// QueryInterface on a 3D interface: as the buffer's.
fn i_query_interface(c: &mut Cpu) -> u32 {
    query(owner(c), arg(c, 1), arg(c, 2))
}

fn f(c: &Cpu, n: u32) -> f32 {
    f32::from_bits(arg(c, n))
}
fn rd_vec(p: u32) -> [f32; 3] {
    let m = mem();
    [0, 4, 8].map(|k| f32::from_bits(m.rd32(p + k)))
}
fn wr_vec(p: u32, v: [f32; 3]) {
    let m = mem();
    for (k, x) in v.iter().enumerate() {
        m.wr32(p + 4 * k as u32, x.to_bits());
    }
}

// ---- IDirectSound3DBuffer (settings apply at once, DS3D_DEFERRED too) ----------------------------

/// Run `f` on the 3D settings of the buffer behind `this`.
fn with_3d(c: &Cpu, f: impl FnOnce(&mut Sound3d)) -> u32 {
    let b = owner(c);
    let mut mx = mixer();
    match mx.voices.get_mut(&b).and_then(|v| v.d3.as_mut()) {
        Some(s) => {
            f(s);
            OK
        }
        None => DSERR_INVALIDPARAM,
    }
}

/// DS3DBUFFER: size, position, velocity, inside and outside cone angle, cone orientation,
/// cone outside volume, min distance, max distance, mode.
fn b3_get_all(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| {
        let m = mem();
        wr_vec(p + 4, s.pos);
        for (k, w) in s.rest.iter().enumerate() {
            m.wr32(p + 16 + 4 * k as u32, *w);
        }
        m.wr32(p + 52, s.min.to_bits());
        m.wr32(p + 56, s.max.to_bits());
        m.wr32(p + 60, s.mode);
    })
}
fn b3_set_all(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| {
        let m = mem();
        s.pos = rd_vec(p + 4);
        for (k, w) in s.rest.iter_mut().enumerate() {
            *w = m.rd32(p + 16 + 4 * k as u32);
        }
        s.min = f32::from_bits(m.rd32(p + 52));
        s.max = f32::from_bits(m.rd32(p + 56));
        s.mode = m.rd32(p + 60);
    })
}
fn b3_get_position(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| wr_vec(p, s.pos))
}
fn b3_set_position(c: &mut Cpu) -> u32 {
    let v = [f(c, 1), f(c, 2), f(c, 3)];
    with_3d(c, |s| s.pos = v)
}
fn b3_get_min(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| mem().wr32(p, s.min.to_bits()))
}
fn b3_set_min(c: &mut Cpu) -> u32 {
    let x = f(c, 1);
    with_3d(c, |s| s.min = x)
}
fn b3_get_max(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| mem().wr32(p, s.max.to_bits()))
}
fn b3_set_max(c: &mut Cpu) -> u32 {
    let x = f(c, 1);
    with_3d(c, |s| s.max = x)
}
fn b3_get_mode(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| mem().wr32(p, s.mode))
}
fn b3_set_mode(c: &mut Cpu) -> u32 {
    let x = arg(c, 1);
    with_3d(c, |s| s.mode = x)
}
/// Velocity and cones are kept for the Get calls only.
fn b3_get_velocity(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| {
        let m = mem();
        for k in 0..3 {
            m.wr32(p + 4 * k, s.rest[k as usize]);
        }
    })
}
fn b3_set_velocity(c: &mut Cpu) -> u32 {
    let v = [arg(c, 1), arg(c, 2), arg(c, 3)];
    with_3d(c, |s| s.rest[..3].copy_from_slice(&v))
}
fn b3_get_cone_angles(c: &mut Cpu) -> u32 {
    let (a, b) = (arg(c, 1), arg(c, 2));
    with_3d(c, |s| {
        let m = mem();
        if a != 0 {
            m.wr32(a, s.rest[3]);
        }
        if b != 0 {
            m.wr32(b, s.rest[4]);
        }
    })
}
fn b3_set_cone_angles(c: &mut Cpu) -> u32 {
    let (a, b) = (arg(c, 1), arg(c, 2));
    with_3d(c, |s| {
        s.rest[3] = a;
        s.rest[4] = b;
    })
}
fn b3_get_cone_orientation(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| {
        let m = mem();
        for k in 0..3 {
            m.wr32(p + 4 * k, s.rest[5 + k as usize]);
        }
    })
}
fn b3_set_cone_orientation(c: &mut Cpu) -> u32 {
    let v = [arg(c, 1), arg(c, 2), arg(c, 3)];
    with_3d(c, |s| s.rest[5..8].copy_from_slice(&v))
}
fn b3_get_cone_volume(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_3d(c, |s| mem().wr32(p, s.rest[8]))
}
fn b3_set_cone_volume(c: &mut Cpu) -> u32 {
    let x = arg(c, 1);
    with_3d(c, |s| s.rest[8] = x)
}

/// IDirectSound3DBuffer, in the SDK's order.
static BUFFER_3D: &[Import] = &[
    ("IDirectSound3DBuffer::QueryInterface", 3, i_query_interface),
    ("IDirectSound3DBuffer::AddRef", 1, i_add_ref),
    ("IDirectSound3DBuffer::Release", 1, i_release),
    ("IDirectSound3DBuffer::GetAllParameters", 2, b3_get_all),
    ("IDirectSound3DBuffer::GetConeAngles", 3, b3_get_cone_angles),
    ("IDirectSound3DBuffer::GetConeOrientation", 2, b3_get_cone_orientation),
    ("IDirectSound3DBuffer::GetConeOutsideVolume", 2, b3_get_cone_volume),
    ("IDirectSound3DBuffer::GetMaxDistance", 2, b3_get_max),
    ("IDirectSound3DBuffer::GetMinDistance", 2, b3_get_min),
    ("IDirectSound3DBuffer::GetMode", 2, b3_get_mode),
    ("IDirectSound3DBuffer::GetPosition", 2, b3_get_position),
    ("IDirectSound3DBuffer::GetVelocity", 2, b3_get_velocity),
    ("IDirectSound3DBuffer::SetAllParameters", 3, b3_set_all),
    ("IDirectSound3DBuffer::SetConeAngles", 4, b3_set_cone_angles),
    ("IDirectSound3DBuffer::SetConeOrientation", 5, b3_set_cone_orientation),
    ("IDirectSound3DBuffer::SetConeOutsideVolume", 3, b3_set_cone_volume),
    ("IDirectSound3DBuffer::SetMaxDistance", 3, b3_set_max),
    ("IDirectSound3DBuffer::SetMinDistance", 3, b3_set_min),
    ("IDirectSound3DBuffer::SetMode", 3, b3_set_mode),
    ("IDirectSound3DBuffer::SetPosition", 5, b3_set_position),
    ("IDirectSound3DBuffer::SetVelocity", 5, b3_set_velocity),
];

// ---- IDirectSound3DListener (one for the whole mixer) --------------------------------------------

fn with_listener(f: impl FnOnce(&mut Listener)) -> u32 {
    f(&mut mixer().listener);
    OK
}

/// DS3DLISTENER: size, position, velocity, front, top, distance, rolloff, doppler factor.
fn l_get_all(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_listener(|l| {
        wr_vec(p + 4, l.pos);
        wr_vec(p + 16, l.vel);
        wr_vec(p + 28, l.front);
        wr_vec(p + 40, l.top);
        let m = mem();
        m.wr32(p + 52, l.distance.to_bits());
        m.wr32(p + 56, l.rolloff.to_bits());
        m.wr32(p + 60, l.doppler.to_bits());
    })
}
fn l_set_all(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_listener(|l| {
        let m = mem();
        l.pos = rd_vec(p + 4);
        l.vel = rd_vec(p + 16);
        l.front = rd_vec(p + 28);
        l.top = rd_vec(p + 40);
        l.distance = f32::from_bits(m.rd32(p + 52));
        l.rolloff = f32::from_bits(m.rd32(p + 56));
        l.doppler = f32::from_bits(m.rd32(p + 60));
    })
}
fn l_get_f(c: &Cpu, g: fn(&Listener) -> f32) -> u32 {
    let p = arg(c, 1);
    with_listener(|l| mem().wr32(p, g(l).to_bits()))
}
fn l_get_distance(c: &mut Cpu) -> u32 {
    l_get_f(c, |l| l.distance)
}
fn l_get_doppler(c: &mut Cpu) -> u32 {
    l_get_f(c, |l| l.doppler)
}
fn l_get_rolloff(c: &mut Cpu) -> u32 {
    l_get_f(c, |l| l.rolloff)
}
fn l_set_distance(c: &mut Cpu) -> u32 {
    let x = f(c, 1);
    with_listener(|l| l.distance = x)
}
fn l_set_doppler(c: &mut Cpu) -> u32 {
    let x = f(c, 1);
    with_listener(|l| l.doppler = x)
}
fn l_set_rolloff(c: &mut Cpu) -> u32 {
    let x = f(c, 1);
    with_listener(|l| l.rolloff = x)
}
fn l_get_orientation(c: &mut Cpu) -> u32 {
    let (a, b) = (arg(c, 1), arg(c, 2));
    with_listener(|l| {
        wr_vec(a, l.front);
        wr_vec(b, l.top);
    })
}
fn l_set_orientation(c: &mut Cpu) -> u32 {
    let (front, top) = ([f(c, 1), f(c, 2), f(c, 3)], [f(c, 4), f(c, 5), f(c, 6)]);
    with_listener(|l| {
        l.front = front;
        l.top = top;
    })
}
fn l_get_position(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_listener(|l| wr_vec(p, l.pos))
}
fn l_set_position(c: &mut Cpu) -> u32 {
    let v = [f(c, 1), f(c, 2), f(c, 3)];
    with_listener(|l| l.pos = v)
}
fn l_get_velocity(c: &mut Cpu) -> u32 {
    let p = arg(c, 1);
    with_listener(|l| wr_vec(p, l.vel))
}
fn l_set_velocity(c: &mut Cpu) -> u32 {
    let v = [f(c, 1), f(c, 2), f(c, 3)];
    with_listener(|l| l.vel = v)
}

/// IDirectSound3DListener, in the SDK's order.
static LISTENER_3D: &[Import] = &[
    ("IDirectSound3DListener::QueryInterface", 3, i_query_interface),
    ("IDirectSound3DListener::AddRef", 1, i_add_ref),
    ("IDirectSound3DListener::Release", 1, i_release),
    ("IDirectSound3DListener::GetAllParameters", 2, l_get_all),
    ("IDirectSound3DListener::GetDistanceFactor", 2, l_get_distance),
    ("IDirectSound3DListener::GetDopplerFactor", 2, l_get_doppler),
    ("IDirectSound3DListener::GetOrientation", 3, l_get_orientation),
    ("IDirectSound3DListener::GetPosition", 2, l_get_position),
    ("IDirectSound3DListener::GetRolloffFactor", 2, l_get_rolloff),
    ("IDirectSound3DListener::GetVelocity", 2, l_get_velocity),
    ("IDirectSound3DListener::SetAllParameters", 3, l_set_all),
    ("IDirectSound3DListener::SetDistanceFactor", 3, l_set_distance),
    ("IDirectSound3DListener::SetDopplerFactor", 3, l_set_doppler),
    ("IDirectSound3DListener::SetOrientation", 8, l_set_orientation),
    ("IDirectSound3DListener::SetPosition", 5, l_set_position),
    ("IDirectSound3DListener::SetRolloffFactor", 3, l_set_rolloff),
    ("IDirectSound3DListener::SetVelocity", 5, l_set_velocity),
    ("IDirectSound3DListener::CommitDeferredSettings", 1, ok),
];

static BUFFER: &[Import] = &[
    ("IDirectSoundBuffer::QueryInterface", 3, b_query_interface),
    ("IDirectSoundBuffer::AddRef", 1, b_add_ref),
    ("IDirectSoundBuffer::Release", 1, b_release),
    ("IDirectSoundBuffer::GetCaps", 2, b_get_caps),
    ("IDirectSoundBuffer::GetCurrentPosition", 3, b_get_current_position),
    ("IDirectSoundBuffer::GetFormat", 4, b_get_format),
    ("IDirectSoundBuffer::GetVolume", 2, b_get_volume),
    ("IDirectSoundBuffer::GetPan", 2, b_get_pan),
    ("IDirectSoundBuffer::GetFrequency", 2, b_get_frequency),
    ("IDirectSoundBuffer::GetStatus", 2, b_get_status),
    ("IDirectSoundBuffer::Initialize", 3, ok),
    ("IDirectSoundBuffer::Lock", 8, b_lock),
    ("IDirectSoundBuffer::Play", 4, b_play),
    ("IDirectSoundBuffer::SetCurrentPosition", 2, b_set_current_position),
    ("IDirectSoundBuffer::SetFormat", 2, b_set_format),
    ("IDirectSoundBuffer::SetVolume", 2, b_set_volume),
    ("IDirectSoundBuffer::SetPan", 2, b_set_pan),
    ("IDirectSoundBuffer::SetFrequency", 2, b_set_frequency),
    ("IDirectSoundBuffer::Stop", 1, b_stop),
    ("IDirectSoundBuffer::Unlock", 5, ok),
    ("IDirectSoundBuffer::Restore", 1, ok),
];

// ---- PlaySoundA -----------------------------------------------------------------------------------

/// A RIFF/WAVE file at `p` (`n` bytes) as a voice.
fn parse_wave(p: u32, n: u32) -> Option<Voice> {
    let m = mem();
    if n < 12 || m.slice(p, 4) != b"RIFF" || m.slice(p + 8, 4) != b"WAVE" {
        return None;
    }
    let (mut at, end) = (p + 12, p + n);
    let (mut fmt, mut data) = (None, None);
    while at + 8 <= end {
        let (id, len) = (m.slice(at, 4).to_vec(), m.rd32(at + 4));
        match &id[..] {
            b"fmt " => fmt = Some(Format::read(at + 8)),
            b"data" => data = Some((at + 8, len.min(end - at - 8))),
            _ => {}
        }
        at += 8 + ((len + 1) & !1);
    }
    let (fmt, (data, bytes)) = (fmt?, data?);
    Some(Voice { data, bytes, fmt, freq: 0, pos: 0.0, playing: true, looping: false, volume: 0, pan: 0, primary: false, refs: 1, d3: None })
}

/// PlaySoundA(sound, module, flags): a WAVE resource, a file or a sound in memory.
fn play_sound(c: &mut Cpu) -> u32 {
    let (s, flags) = (arg(c, 0), arg(c, 2));
    const SND_ASYNC: u32 = 1;
    const SND_MEMORY: u32 = 4;
    const SND_LOOP: u32 = 8;
    const SND_NOSTOP: u32 = 0x10;
    const SND_FILENAME: u32 = 0x2_0000;
    const SND_RESOURCE: u32 = 0x4_0004;
    if s == 0 {
        mixer().wave = None;
        return 1;
    }
    if flags & SND_NOSTOP != 0 && mixer().wave.is_some() {
        return 0;
    }
    let found = if flags & SND_RESOURCE == SND_RESOURCE {
        resource(ResId::Name("WAVE"), ResId::from_guest(s))
    } else if flags & SND_MEMORY != 0 {
        Some((s, 1 << 24))
    } else if flags & SND_FILENAME != 0 {
        std::fs::read(host_path(&cstr(s))).ok().map(|b| {
            let p = alloc(b.len() as u32);
            mem().slice(p, b.len()).copy_from_slice(&b);
            (p, b.len() as u32)
        })
    } else {
        None
    };
    let Some(mut v) = found.and_then(|(p, n)| parse_wave(p, n)) else {
        log!("warn: PlaySoundA({s:#x}, flags {flags:#x}): sound not found");
        return 0;
    };
    v.looping = flags & SND_LOOP != 0;
    let secs = v.frames() as f64 / v.fmt.rate as f64;
    mixer().wave = Some(v);
    if flags & SND_ASYNC == 0 && flags & SND_LOOP == 0 {
        std::thread::sleep(Duration::from_secs_f64(secs));
    }
    1
}

pub const IMPORTS: &[Import] = &[
    ("DirectSoundCreate", 3, direct_sound_create),
    ("#1", 3, direct_sound_create), // DirectSoundCreate by ordinal
    ("DirectSoundEnumerateA", 2, direct_sound_enumerate),
    ("PlaySoundA", 3, play_sound),
];
