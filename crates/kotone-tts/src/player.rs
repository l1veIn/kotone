use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use crate::{Control, SynthesizedSpeech, CANCELLED};

pub fn is_virtual_cable_output(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("cable input")
        || (lower.contains("vb-audio") && lower.contains("virtual"))
        || lower.contains("voicemeeter")
}

pub fn default_output_device_name() -> Option<String> {
    cpal::default_host()
        .default_output_device()
        .and_then(|d| d.name().ok())
}

pub fn list_output_device_names() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for device in devices {
        if let Ok(name) = device.name() {
            if !names.iter().any(|existing: &String| existing == &name) {
                names.push(name);
            }
        }
    }
    names
}

pub fn resolve_mirror_device(configured: &str, available_outputs: &[String]) -> Option<String> {
    let trimmed = configured.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    if trimmed.is_empty() {
        if let Some(exact_cable) = available_outputs
            .iter()
            .find(|name| name.eq_ignore_ascii_case("CABLE Input (VB-Audio Virtual Cable)"))
        {
            return Some(exact_cable.clone());
        }
        return available_outputs
            .iter()
            .find(|name| is_virtual_cable_output(name))
            .cloned();
    }
    available_outputs
        .iter()
        .find(|name| name == &trimmed)
        .or_else(|| {
            available_outputs
                .iter()
                .find(|name| name.eq_ignore_ascii_case(trimmed))
        })
        .cloned()
}

pub(crate) fn find_output_device(host: &cpal::Host, name: &str) -> Option<cpal::Device> {
    let devices: Vec<cpal::Device> = host.output_devices().ok()?.collect();
    devices
        .iter()
        .find(|device| device.name().ok().as_deref() == Some(name))
        .or_else(|| {
            devices.iter().find(|device| {
                device
                    .name()
                    .ok()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
            })
        })
        .cloned()
}

fn open_stream_on_device(
    device: &cpal::Device,
    audio: Arc<SynthesizedSpeech>,
    volume: u16,
    control: Arc<Control>,
    ticket: u64,
    complete: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, String> {
    let supported = device
        .default_output_config()
        .map_err(|err| err.to_string())?;
    let config: cpal::StreamConfig = supported.clone().into();
    let data = StreamData {
        audio,
        channels: config.channels as usize,
        output_rate: config.sample_rate.0,
        volume: volume as f32 / 100.0,
        position: 0.0,
        complete,
        control,
        ticket,
    };
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(device, &config, data, error),
        cpal::SampleFormat::I16 => stream::<i16>(device, &config, data, error),
        cpal::SampleFormat::U16 => stream::<u16>(device, &config, data, error),
        format => return Err(format!("暂不支持音频输出格式：{format}")),
    }
    .map_err(|err| format!("无法打开语音输出设备：{err}"))?;
    Ok(stream)
}

pub(crate) fn play_with_mirror(
    audio: Arc<SynthesizedSpeech>,
    volume: u16,
    control: Arc<Control>,
    ticket: u64,
    mirror_device: Option<&str>,
) -> Result<(), String> {
    let _lease = control.begin_playback(ticket)?;
    if volume == 0 {
        kotone_core::log::log("speech: volume is 0, nothing played");
        return Ok(());
    }
    // 合成结果是空的（服务商返回了无法解码或没有声音的数据）：报错，不要假装“播完了”。
    if audio.samples.is_empty() || audio.sample_rate == 0 {
        return Err("语音合成的结果是空的，没有可以播放的声音".into());
    }
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or("未找到系统默认音频输出设备")?;
    let primary_name = device.name().unwrap_or_default();
    // 试听“没声音”时要能查：记下放到哪个设备、放了多长。
    kotone_core::log::log(&format!(
        "speech: playing {:.1}s at {} Hz on \"{}\" volume={volume}",
        audio.samples.len() as f64 / audio.sample_rate as f64,
        audio.sample_rate,
        primary_name
    ));
    let duration = Duration::from_secs_f64(audio.samples.len() as f64 / audio.sample_rate as f64);
    let complete = Arc::new(AtomicBool::new(false));
    let error = Arc::new(Mutex::new(None::<String>));
    let stream = open_stream_on_device(
        &device,
        audio.clone(),
        volume,
        control.clone(),
        ticket,
        complete.clone(),
        error.clone(),
    )?;
    if !control.current(ticket) {
        return Err(CANCELLED.into());
    }
    let mut mirror = mirror_device
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case(&primary_name))
        .and_then(|target| {
            let Some(dev) = find_output_device(&host, target) else {
                kotone_core::log::log(&format!(
                    "speech mirror: output device \"{target}\" not found, playing on headphones only"
                ));
                return None;
            };
            let mirror_complete = Arc::new(AtomicBool::new(false));
            let mirror_error = Arc::new(Mutex::new(None::<String>));
            match open_stream_on_device(
                &dev,
                audio.clone(),
                volume,
                control.clone(),
                ticket,
                mirror_complete.clone(),
                mirror_error.clone(),
            ) {
                Ok(mirror_stream) => {
                    if let Err(err) = mirror_stream.play() {
                        kotone_core::log::log(&format!(
                            "speech mirror: failed to start \"{target}\" ({err}), playing on headphones only"
                        ));
                        None
                    } else {
                        kotone_core::log::log(&format!("speech mirror: mirrored to \"{target}\""));
                        Some((mirror_stream, mirror_complete, mirror_error))
                    }
                }
                Err(err) => {
                    kotone_core::log::log(&format!(
                        "speech mirror: failed to open \"{target}\" ({err}), playing on headphones only"
                    ));
                    None
                }
            }
        });
    stream
        .play()
        .map_err(|error| format!("无法播放本地语音：{error}"))?;
    let started = Instant::now();
    let mut finished_at = None;
    loop {
        if !control.current(ticket) {
            return Err(CANCELLED.into());
        }
        if let Some(error) = error.lock().unwrap().take() {
            return Err(error);
        }
        let mirror_failed = if let Some((_, _, ref m_err)) = mirror {
            if let Some(err) = m_err.lock().unwrap().take() {
                kotone_core::log::log(&format!(
                    "speech mirror: stream failed ({err}), continuing on headphones only"
                ));
                true
            } else {
                false
            }
        } else {
            false
        };
        if mirror_failed {
            mirror = None;
        }
        let mirror_done = match mirror.as_ref() {
            Some((_, m_complete, _)) => m_complete.load(Ordering::SeqCst),
            None => true,
        };
        if complete.load(Ordering::SeqCst) && mirror_done {
            // The callback filled the last buffer; keep the device alive while
            // it drains, otherwise its last syllable may be cut off.
            if finished_at.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(200)
            {
                return Ok(());
            }
        }
        if started.elapsed() > duration + Duration::from_secs(3) {
            return Err("本地语音输出设备未及时完成".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // Locals drop in reverse order: stream closes before _lease releases the
    // capture barrier on every return path, including device errors.
}

struct StreamData {
    audio: Arc<SynthesizedSpeech>,
    channels: usize,
    output_rate: u32,
    volume: f32,
    position: f64,
    complete: Arc<AtomicBool>,
    control: Arc<Control>,
    ticket: u64,
}

fn stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut data: StreamData,
    error: Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    device.build_output_stream(
        config,
        move |output: &mut [T], _| {
            let step = data.audio.sample_rate as f64 / data.output_rate as f64;
            for frame in output.chunks_mut(data.channels) {
                let index = data.position as usize;
                let sample = if data.control.current(data.ticket)
                    && index < data.audio.samples.len()
                {
                    let next = data
                        .audio
                        .samples
                        .get(index + 1)
                        .copied()
                        .unwrap_or(data.audio.samples[index]);
                    let fraction = (data.position - index as f64) as f32;
                    (data.audio.samples[index] * (1.0 - fraction) + next * fraction) * data.volume
                } else {
                    0.0
                };
                #[cfg(test)]
                if sample.abs() > 0.0001 {
                    data.control.rendered_audio.store(true, Ordering::SeqCst);
                }
                frame.fill(T::from_sample(sample.clamp(-1.0, 1.0)));
                data.position += step;
                if data.position as usize >= data.audio.samples.len() {
                    data.complete.store(true, Ordering::SeqCst);
                }
            }
        },
        move |failure| {
            *error.lock().unwrap() = Some(format!("语音输出设备错误：{failure}"));
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_mirror_device_auto_explicit_none_and_missing() {
        let outputs = vec![
            "Speakers (Realtek High Definition Audio)".to_string(),
            "CABLE Input (VB-Audio Virtual Cable)".to_string(),
            "Headphones (USB)".to_string(),
        ];
        // Empty config auto-picks CABLE Input
        assert_eq!(
            resolve_mirror_device("", &outputs).as_deref(),
            Some("CABLE Input (VB-Audio Virtual Cable)")
        );
        // "none" disables mirror explicitly
        assert_eq!(resolve_mirror_device("none", &outputs), None);
        assert_eq!(resolve_mirror_device(" NONE ", &outputs), None);
        // Explicit configured device matches case-insensitively
        assert_eq!(
            resolve_mirror_device("headphones (usb)", &outputs).as_deref(),
            Some("Headphones (USB)")
        );
        // Missing explicit device falls back gracefully to None
        assert_eq!(resolve_mirror_device("Missing Device", &outputs), None);

        // No virtual cable installed -> auto returns None
        let no_cable = vec!["Speakers (Realtek High Definition Audio)".to_string()];
        assert_eq!(resolve_mirror_device("", &no_cable), None);

        // Other virtual cable naming falls back to is_virtual_cable_output
        let alt_cable = vec!["Speakers".to_string(), "VB-Audio Virtual AUX".to_string()];
        assert_eq!(
            resolve_mirror_device("", &alt_cable).as_deref(),
            Some("VB-Audio Virtual AUX")
        );
    }
}
