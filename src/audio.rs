use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    time::Duration,
};
use symphonia::core::{audio::SampleBuffer, errors::Error, io::MediaSourceStream, probe::Hint};
use tinyasr::{Event, Word};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn add(s: &mut String, words: Vec<Word>) {
    for w in words {
        if !s.is_empty() && !w.join {
            s.push(' ')
        }
        s.push_str(&w.text)
    }
}
#[derive(Default)]
struct Mono {
    phase: u64,
    clean: bool,
    previous: Option<f32>,
}
impl Mono {
    fn convert(&mut self, data: &[f32], channels: usize, rate: u32) -> Vec<f32> {
        assert!(rate > 0);
        let hz = if self.clean { 48000 } else { 16000 };
        let mut out = vec![];
        for frame in data.chunks_exact(channels) {
            let sample = frame.iter().sum::<f32>() / channels as f32;
            if let Some(prev) = self.previous {
                while self.phase <= hz {
                    out.push(prev + (sample - prev) * (self.phase as f32 / hz as f32));
                    self.phase += rate as u64;
                }
                self.phase -= hz;
            } else {
                out.push(sample);
                self.phase = rate as u64;
            }
            self.previous = Some(sample);
        }
        out
    }
}
pub fn run(
    path: Option<PathBuf>,
    lang: &str,
    tx: &Sender<String>,
    stop: &AtomicBool,
    clean: bool,
    terms: crate::terms::Terms,
) -> Result<()> {
    let phrases = terms.phrases();
    let hints: Vec<&str> = phrases.iter().map(String::as_str).collect();
    let load_models = || {
        tinyasr::Models::load(tinyasr::Files {
            asr: include_bytes!("../models/en-fa.tzf"),
            vad: include_bytes!("../models/silero_vad.onnx"),
        })
    };
    let mut mono = Mono::default();
    let mut text = String::new();
    if let Some(p) = path {
        let models = load_models()?;
        let input = MediaSourceStream::new(Box::new(std::fs::File::open(p)?), Default::default());
        let mut format = symphonia::default::get_probe()
            .format(
                &Hint::new(),
                input,
                &Default::default(),
                &Default::default(),
            )?
            .format;
        let track = format.default_track().ok_or("No audio track")?;
        let id = track.id;
        let mut decoder =
            symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
        let mut pcm = Vec::new();
        let mut tr = tinyasr::Transcription::new(&models, lang, 4)?;
        if !hints.is_empty() {
            tr.set_context_phrases(&hints, 0.7);
        }
        tx.send("#Transcribing…".into())?;
        while !stop.load(Ordering::Relaxed) {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e.into()),
            };
            if packet.track_id() != id {
                continue;
            }
            let decoded = decoder.decode(&packet)?;
            let spec = *decoded.spec();
            let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            buf.copy_interleaved_ref(decoded);
            pcm.extend(mono.convert(buf.samples(), spec.channels.count(), spec.rate));
            if pcm.len() < 16000 * 25 {
                continue;
            }
            tr.push(&pcm);
            pcm.clear();
            for words in tr.by_ref() {
                add(&mut text, words);
                tx.send(terms.render(&text, false))?
            }
        }
        tr.push(&pcm);
        tr.finish();
        for words in tr {
            add(&mut text, words)
        }
    } else {
        #[cfg(target_os = "macos")]
        if crate::macos::microphone_denied() {
            return Err("Microphone access denied".into());
        }
        let dev = cpal::default_host()
            .default_input_device()
            .ok_or("No microphone")?;
        let config = dev.default_input_config()?;
        let (send, recv) = mpsc::sync_channel(128);
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => capture::<f32>(&dev, &config.into(), send, clean)?,
            cpal::SampleFormat::I16 => capture::<i16>(&dev, &config.into(), send, clean)?,
            cpal::SampleFormat::U16 => capture::<u16>(&dev, &config.into(), send, clean)?,
            _ => return Err("Unsupported microphone format".into()),
        };
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        stream.play()?;
        let models = load_models()?;
        let mut session = tinyasr::Session::new(&models, lang, Default::default())?;
        if !hints.is_empty() {
            session.set_context_phrases(&hints, 0.7);
        }
        let mut cleaner = clean.then(crate::noise::Cleaner::new);
        tx.send("#Listening…".into())?;
        while !stop.load(Ordering::Relaxed) {
            let data = match recv.recv_timeout(Duration::from_millis(100)) {
                Ok(v) => v?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Err("Microphone disconnected".into()),
            };
            let data = if let Some(c) = &mut cleaner {
                c.push(&data)
            } else {
                data
            };
            if data.is_empty() {
                continue;
            }
            let rms = (data.iter().map(|v| v * v).sum::<f32>() / data.len().max(1) as f32).sqrt();
            let _ = tx.send(format!("#level:{}", (rms * 12.).min(1.)));
            for event in session.push(&data) {
                match event {
                    Event::Commit(w) => {
                        add(&mut text, w);
                        tx.send(terms.render(&text, false))?
                    }
                    Event::Partial { open, tail } => {
                        let mut draft = text.clone();
                        add(&mut draft, open);
                        add(&mut draft, tail);
                        tx.send(format!("#partial:{}", terms.render(&draft, true)))?
                    }
                    _ => {}
                }
            }
        }
        drop(stream);
        let mut tail = Vec::new();
        for data in recv.try_iter().flatten() {
            if let Some(c) = &mut cleaner {
                tail.extend(c.push(&data));
            } else {
                tail.extend(data);
            }
        }
        if let Some(c) = &mut cleaner {
            tail.extend(c.finish());
        }
        for data in tail.chunks(640) {
            for e in session.push(&data) {
                if let Event::Commit(w) = e {
                    add(&mut text, w)
                }
            }
        }
        for e in session.finish() {
            match e {
                Event::Commit(w) => add(&mut text, w),
                Event::Replace(w) => {
                    text.clear();
                    add(&mut text, w)
                }
                _ => {}
            }
        }
    }
    if text.is_empty() {
        return Err("No speech detected".into());
    }
    let result = terms.render(&text, false);
    tx.send(if lang == "fa" { crate::persian::review(&result) } else { result })?;
    Ok(())
}
fn capture<T: cpal::SizedSample>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    send: mpsc::SyncSender<std::result::Result<Vec<f32>, String>>,
    clean: bool,
) -> Result<cpal::Stream>
where
    f32: cpal::FromSample<T>,
{
    let mut mono = Mono {
        clean,
        ..Default::default()
    };
    let rate = cfg.sample_rate.0;
    let channels = cfg.channels as usize;
    let err = send.clone();
    Ok(dev.build_input_stream(
        cfg,
        move |data: &[T], _| {
            let floats: Vec<f32> = data.iter().map(|x| x.to_sample::<f32>()).collect();
            let _ = send.try_send(Ok(mono.convert(&floats, channels, rate)));
        },
        move |e| {
            let _ = err.try_send(Err(e.to_string()));
        },
        None,
    )?)
}
#[test]
fn load_languages() {
    let m = tinyasr::Models::load(tinyasr::Files {
        asr: include_bytes!("../models/en-fa.tzf"),
        vad: include_bytes!("../models/silero_vad.onnx"),
    })
    .unwrap();
    for lang in ["fa", "en"] {
        tinyasr::Transcription::new(&m, lang, 4).unwrap();
        tinyasr::Session::new(&m, lang, Default::default()).unwrap();
    }
}
#[test]
#[ignore]
fn sample() {
    let (tx, rx) = mpsc::channel();
    run(
        Some(std::env::var("NEVISA_SAMPLE").unwrap().into()),
        "en",
        &tx,
        &AtomicBool::new(false),
        false,
        Default::default(),
    )
    .unwrap();
    let text = rx.try_iter().last().unwrap();
    println!("{text}");
    assert!(!text.is_empty());
}
#[test]
#[ignore]
fn live_sample_before_finish() {
    let models = tinyasr::Models::load(tinyasr::Files {
        asr: include_bytes!("../models/en-fa.tzf"),
        vad: include_bytes!("../models/silero_vad.onnx"),
    })
    .unwrap();
    let mut session = tinyasr::Session::new(&models, "en", Default::default()).unwrap();
    let mut samples: Vec<_> = std::fs::read("target/sample.pcm")
        .unwrap()
        .chunks_exact(2)
        .map(|a| i16::from_le_bytes([a[0], a[1]]) as f32 / 32768.)
        .collect();
    samples.extend(vec![0.; 16000]);
    let mut heard = false;
    for (i, chunk) in samples.chunks(640).enumerate() {
        for e in session.push(chunk) {
            let mut phrase = String::new();
            match e {
                Event::Commit(w) => add(&mut phrase, w),
                Event::Partial { open, tail } => {
                    add(&mut phrase, open);
                    add(&mut phrase, tail)
                }
                _ => continue,
            }
            println!("{}ms {phrase}", (i + 1) * 40);
            heard |= phrase.to_lowercase().contains("center");
        }
    }
    assert!(heard, "last word missing before finish");
}
#[test]
fn test_rate() {
    assert_eq!(
        Mono::default().convert(&vec![0.5; 88200], 2, 44100),
        vec![0.5; 16000]
    )
}
