//! 独立 RVC 推理子进程（`kotone.exe __rvc-worker`）与长度前缀二进制 IPC 协议。

use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::ort_ffi::OrtRvcEngine;
use super::{F0Engine, InferenceDevice, RvcVoiceParams};

/// 单帧最大长度保护（32 MiB），防止损坏长度前缀导致内存溢出。
const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 宿主/插件发往 `__rvc-worker` 的请求帧。
#[derive(Debug, Clone, PartialEq)]
pub enum WorkerRequest {
    Init {
        runtime_dir: String,
        contentvec_path: String,
        f0_path: String,
        f0_engine: F0Engine,
        voice_path: String,
        sample_rate: u32,
        device: InferenceDevice,
    },
    UpdateParams {
        pitch_semitones: f32,
        rms_mix_rate: f32,
        f0_engine: F0Engine,
    },
    InferChunk {
        seq: u64,
        samples_16k: Vec<f32>,
        pitch_semitones: f32,
        rms_mix_rate: f32,
    },
    Shutdown,
}

/// `__rvc-worker` 回传给主进程的响应帧。
#[derive(Debug, Clone, PartialEq)]
pub enum WorkerResponse {
    Ready {
        active_device: String,
        model_sample_rate: u32,
    },
    ChunkResult {
        seq: u64,
        samples_out: Vec<f32>,
        out_sample_rate: u32,
        infer_ms: u32,
        active_device: String,
    },
    Error {
        message: String,
    },
    Ack,
}

// ---------------------------------------------------------------------------
// 二进制编解码（4 字节小端 u32 长度前缀 + 1 字节 Tag + 紧凑二进制字段）
// ---------------------------------------------------------------------------

struct BinWriter(Vec<u8>);

impl BinWriter {
    fn new(tag: u8) -> Self {
        Self(vec![tag])
    }

    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn f32(&mut self, v: f32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn str(&mut self, s: &str) {
        let bytes = s.as_bytes();
        self.u32(bytes.len() as u32);
        self.0.extend_from_slice(bytes);
    }

    fn f32_slice(&mut self, slice: &[f32]) {
        self.u32(slice.len() as u32);
        for &v in slice {
            self.f32(v);
        }
    }

    fn finish(self) -> Vec<u8> {
        self.0
    }
}

struct BinReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.buf.len() {
            return Err("二进制 IPC 帧提前截断".into());
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, String> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn f32(&mut self) -> Result<f32, String> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn string(&mut self) -> Result<String, String> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|e| format!("IPC 字符串 UTF-8 非法：{e}"))
    }

    fn f32_vec(&mut self) -> Result<Vec<f32>, String> {
        let count = self.u32()? as usize;
        if count > MAX_FRAME_BYTES / 4 {
            return Err("IPC 音频向量长度超限".into());
        }
        let raw = self.take(count * 4)?;
        let mut out = Vec::with_capacity(count);
        for chunk in raw.as_chunks::<4>().0 {
            out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(out)
    }
}

fn encode_f0(e: F0Engine) -> u8 {
    match e {
        F0Engine::Fcpe => 0,
        F0Engine::Rmvpe => 1,
    }
}

fn decode_f0(v: u8) -> Result<F0Engine, String> {
    match v {
        0 => Ok(F0Engine::Fcpe),
        1 => Ok(F0Engine::Rmvpe),
        other => Err(format!("未知 F0Engine 编码：{other}")),
    }
}

fn encode_device(d: InferenceDevice) -> u8 {
    match d {
        InferenceDevice::Auto => 0,
        InferenceDevice::Cpu => 1,
    }
}

fn decode_device(v: u8) -> Result<InferenceDevice, String> {
    match v {
        0 => Ok(InferenceDevice::Auto),
        1 => Ok(InferenceDevice::Cpu),
        other => Err(format!("未知 InferenceDevice 编码：{other}")),
    }
}

pub fn encode_request(req: &WorkerRequest) -> Vec<u8> {
    match req {
        WorkerRequest::Init {
            runtime_dir,
            contentvec_path,
            f0_path,
            f0_engine,
            voice_path,
            sample_rate,
            device,
        } => {
            let mut w = BinWriter::new(1);
            w.str(runtime_dir);
            w.str(contentvec_path);
            w.str(f0_path);
            w.u8(encode_f0(*f0_engine));
            w.str(voice_path);
            w.u32(*sample_rate);
            w.u8(encode_device(*device));
            w.finish()
        }
        WorkerRequest::UpdateParams {
            pitch_semitones,
            rms_mix_rate,
            f0_engine,
        } => {
            let mut w = BinWriter::new(2);
            w.f32(*pitch_semitones);
            w.f32(*rms_mix_rate);
            w.u8(encode_f0(*f0_engine));
            w.finish()
        }
        WorkerRequest::InferChunk {
            seq,
            samples_16k,
            pitch_semitones,
            rms_mix_rate,
        } => {
            let mut w = BinWriter::new(3);
            w.u64(*seq);
            w.f32(*pitch_semitones);
            w.f32(*rms_mix_rate);
            w.f32_slice(samples_16k);
            w.finish()
        }
        WorkerRequest::Shutdown => BinWriter::new(4).finish(),
    }
}

pub fn decode_request(payload: &[u8]) -> Result<WorkerRequest, String> {
    let mut r = BinReader::new(payload);
    let tag = r.u8()?;
    match tag {
        1 => Ok(WorkerRequest::Init {
            runtime_dir: r.string()?,
            contentvec_path: r.string()?,
            f0_path: r.string()?,
            f0_engine: decode_f0(r.u8()?)?,
            voice_path: r.string()?,
            sample_rate: r.u32()?,
            device: decode_device(r.u8()?)?,
        }),
        2 => Ok(WorkerRequest::UpdateParams {
            pitch_semitones: r.f32()?,
            rms_mix_rate: r.f32()?,
            f0_engine: decode_f0(r.u8()?)?,
        }),
        3 => Ok(WorkerRequest::InferChunk {
            seq: r.u64()?,
            pitch_semitones: r.f32()?,
            rms_mix_rate: r.f32()?,
            samples_16k: r.f32_vec()?,
        }),
        4 => Ok(WorkerRequest::Shutdown),
        other => Err(format!("未知 WorkerRequest tag: {other}")),
    }
}

pub fn encode_response(resp: &WorkerResponse) -> Vec<u8> {
    match resp {
        WorkerResponse::Ready {
            active_device,
            model_sample_rate,
        } => {
            let mut w = BinWriter::new(1);
            w.str(active_device);
            w.u32(*model_sample_rate);
            w.finish()
        }
        WorkerResponse::ChunkResult {
            seq,
            samples_out,
            out_sample_rate,
            infer_ms,
            active_device,
        } => {
            let mut w = BinWriter::new(2);
            w.u64(*seq);
            w.u32(*out_sample_rate);
            w.u32(*infer_ms);
            w.str(active_device);
            w.f32_slice(samples_out);
            w.finish()
        }
        WorkerResponse::Error { message } => {
            let mut w = BinWriter::new(3);
            w.str(message);
            w.finish()
        }
        WorkerResponse::Ack => BinWriter::new(4).finish(),
    }
}

pub fn decode_response(payload: &[u8]) -> Result<WorkerResponse, String> {
    let mut r = BinReader::new(payload);
    let tag = r.u8()?;
    match tag {
        1 => Ok(WorkerResponse::Ready {
            active_device: r.string()?,
            model_sample_rate: r.u32()?,
        }),
        2 => Ok(WorkerResponse::ChunkResult {
            seq: r.u64()?,
            out_sample_rate: r.u32()?,
            infer_ms: r.u32()?,
            active_device: r.string()?,
            samples_out: r.f32_vec()?,
        }),
        3 => Ok(WorkerResponse::Error {
            message: r.string()?,
        }),
        4 => Ok(WorkerResponse::Ack),
        other => Err(format!("未知 WorkerResponse tag: {other}")),
    }
}

pub fn write_frame<W: Write>(w: &mut W, payload: &[u8]) -> Result<(), String> {
    let len = u32::try_from(payload.len()).map_err(|_| "IPC 帧过大".to_string())?;
    w.write_all(&len.to_le_bytes())
        .map_err(|e| format!("写 IPC 长度失败：{e}"))?;
    w.write_all(payload)
        .map_err(|e| format!("写 IPC 内容失败：{e}"))?;
    w.flush().map_err(|e| format!("刷新 IPC 管道失败：{e}"))?;
    Ok(())
}

/// 读取一帧二进制负载；遇到干净 EOF 时返回 `Ok(None)`。
pub fn read_frame<R: Read>(r: &mut R) -> Result<Option<Vec<u8>>, String> {
    let mut len_buf = [0_u8; 4];
    match r.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(format!("读 IPC 长度失败：{e}")),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(format!("IPC 帧长度非法：{len}"));
    }
    let mut buf = vec![0_u8; len];
    r.read_exact(&mut buf)
        .map_err(|e| format!("读 IPC 负载失败：{e}"))?;
    Ok(Some(buf))
}

// ---------------------------------------------------------------------------
// 推理后端抽象 + 子进程客户端 + Mock 实现
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct WorkerChunkOutput {
    pub seq: u64,
    pub samples_out: Vec<f32>,
    pub out_sample_rate: u32,
    pub infer_ms: u32,
    pub active_device: String,
}

/// RVC 推理后端抽象（真实子进程 [`RvcWorkerClient`] 与测试用 [`MockRvcBackend`] 共享此接口）。
pub trait RvcInferenceBackend: Send {
    fn infer_chunk(
        &mut self,
        seq: u64,
        samples_16k: &[f32],
        pitch_semitones: f32,
        rms_mix_rate: f32,
        timeout: Duration,
    ) -> Result<WorkerChunkOutput, String>;

    fn update_params(&mut self, params: &RvcVoiceParams) -> Result<(), String>;
    fn active_device(&self) -> Option<String>;
    fn model_sample_rate(&self) -> u32;
    fn shutdown(&mut self);
}

/// 启动 `kotone.exe __rvc-worker` 所需的路径与设备参数。
#[derive(Debug, Clone)]
pub struct WorkerLaunchConfig {
    pub runtime_dir: PathBuf,
    pub contentvec_path: PathBuf,
    pub f0_path: PathBuf,
    pub f0_engine: F0Engine,
    pub voice_path: PathBuf,
    pub sample_rate: u32,
    pub device: InferenceDevice,
}

/// 托管 `kotone.exe __rvc-worker` 子进程的客户端（支持每块严格超时，Drop 时立即清理）。
pub struct RvcWorkerClient {
    child: Option<Child>,
    stdin: Option<BufWriter<ChildStdin>>,
    rx: Receiver<Result<WorkerResponse, String>>,
    reader_thread: Option<JoinHandle<()>>,
    active_device: Option<String>,
    model_sample_rate: u32,
}

impl RvcWorkerClient {
    pub fn spawn(cfg: &WorkerLaunchConfig) -> Result<Self, String> {
        let exe =
            std::env::current_exe().map_err(|e| format!("获取当前可执行文件路径失败：{e}"))?;
        let mut cmd = Command::new(exe);
        cmd.arg("__rvc-worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 RVC 推理子进程失败：{e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "RVC 子进程缺少 stdin 管道".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "RVC 子进程缺少 stdout 管道".to_string())?;

        let (tx, rx) = mpsc::channel();
        let reader_thread = std::thread::Builder::new()
            .name("kotone-rvc-ipc-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    match read_frame(&mut reader) {
                        Ok(Some(bytes)) => {
                            let parsed = decode_response(&bytes);
                            if tx.send(parsed).is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("启动 IPC 读取线程失败：{e}"))?;

        let mut client = Self {
            child: Some(child),
            stdin: Some(BufWriter::new(stdin)),
            rx,
            reader_thread: Some(reader_thread),
            active_device: None,
            model_sample_rate: cfg.sample_rate,
        };

        let init_req = WorkerRequest::Init {
            runtime_dir: cfg.runtime_dir.to_string_lossy().into_owned(),
            contentvec_path: cfg.contentvec_path.to_string_lossy().into_owned(),
            f0_path: cfg.f0_path.to_string_lossy().into_owned(),
            f0_engine: cfg.f0_engine,
            voice_path: cfg.voice_path.to_string_lossy().into_owned(),
            sample_rate: cfg.sample_rate,
            device: cfg.device,
        };
        if let Err(e) = client.send_request(&init_req) {
            client.shutdown();
            return Err(e);
        }

        match client.recv_timeout(Duration::from_secs(20)) {
            Ok(WorkerResponse::Ready {
                active_device,
                model_sample_rate,
            }) => {
                client.active_device = Some(active_device);
                client.model_sample_rate = model_sample_rate;
                Ok(client)
            }
            Ok(WorkerResponse::Error { message }) => {
                client.shutdown();
                Err(message)
            }
            Ok(other) => {
                client.shutdown();
                Err(format!("RVC 子进程握手返回意外响应：{other:?}"))
            }
            Err(e) => {
                client.shutdown();
                Err(format!("RVC 子进程初始化超时或失败：{e}"))
            }
        }
    }

    fn send_request(&mut self, req: &WorkerRequest) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("RVC 子进程已关闭".into());
        };
        let payload = encode_request(req);
        write_frame(stdin, &payload)
    }

    fn recv_timeout(&mut self, timeout: Duration) -> Result<WorkerResponse, String> {
        match self.rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => Err("RVC 推理超时".into()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("RVC 子进程管道已断开".into()),
        }
    }
}

impl RvcInferenceBackend for RvcWorkerClient {
    fn infer_chunk(
        &mut self,
        seq: u64,
        samples_16k: &[f32],
        pitch_semitones: f32,
        rms_mix_rate: f32,
        timeout: Duration,
    ) -> Result<WorkerChunkOutput, String> {
        let req = WorkerRequest::InferChunk {
            seq,
            samples_16k: samples_16k.to_vec(),
            pitch_semitones,
            rms_mix_rate,
        };
        self.send_request(&req)?;

        let deadline = Instant::now() + timeout;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err("RVC 推理超时".into());
            }
            match self.recv_timeout(rem)? {
                WorkerResponse::ChunkResult {
                    seq: got_seq,
                    samples_out,
                    out_sample_rate,
                    infer_ms,
                    active_device,
                } => {
                    // 丢弃迟到的旧块响应，只接收匹配当前 seq 的结果
                    if got_seq < seq {
                        continue;
                    }
                    self.active_device = Some(active_device.clone());
                    return Ok(WorkerChunkOutput {
                        seq: got_seq,
                        samples_out,
                        out_sample_rate,
                        infer_ms,
                        active_device,
                    });
                }
                WorkerResponse::Error { message } => return Err(message),
                WorkerResponse::Ack => continue,
                WorkerResponse::Ready { .. } => continue,
            }
        }
    }

    fn update_params(&mut self, params: &RvcVoiceParams) -> Result<(), String> {
        self.send_request(&WorkerRequest::UpdateParams {
            pitch_semitones: params.pitch_semitones,
            rms_mix_rate: params.rms_mix_rate,
            f0_engine: params.f0_engine,
        })?;
        match self.recv_timeout(Duration::from_millis(500))? {
            WorkerResponse::Ack => Ok(()),
            WorkerResponse::Error { message } => Err(message),
            _ => Ok(()),
        }
    }

    fn active_device(&self) -> Option<String> {
        self.active_device.clone()
    }

    fn model_sample_rate(&self) -> u32 {
        self.model_sample_rate
    }

    fn shutdown(&mut self) {
        if self.stdin.is_some() {
            let _ = self.send_request(&WorkerRequest::Shutdown);
            self.stdin.take();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RvcWorkerClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 测试用 Mock RVC 后端（可模拟正常延迟、超长卡顿触发超时回退、或错误）。
pub struct MockRvcBackend {
    pub model_sample_rate: u32,
    pub active_device: String,
    pub infer_delay: Duration,
    pub force_error: Option<String>,
    pub gain: f32,
    pub calls: usize,
    pub last_window_len: Option<usize>,
    pub shutdown_called: bool,
}

impl Default for MockRvcBackend {
    fn default() -> Self {
        Self {
            model_sample_rate: 40_000,
            active_device: "MockDirectML".to_string(),
            infer_delay: Duration::ZERO,
            force_error: None,
            gain: 0.9,
            calls: 0,
            last_window_len: None,
            shutdown_called: false,
        }
    }
}

impl RvcInferenceBackend for MockRvcBackend {
    fn infer_chunk(
        &mut self,
        seq: u64,
        samples_16k: &[f32],
        _pitch_semitones: f32,
        _rms_mix_rate: f32,
        timeout: Duration,
    ) -> Result<WorkerChunkOutput, String> {
        self.calls += 1;
        self.last_window_len = Some(samples_16k.len());
        if self.infer_delay > timeout {
            return Err("RVC 推理超时".into());
        }
        if !self.infer_delay.is_zero() {
            std::thread::sleep(self.infer_delay);
        }
        if let Some(err) = &self.force_error {
            return Err(err.clone());
        }
        let samples_out = super::sola::resample_sinc(samples_16k, 16_000, self.model_sample_rate)
            .into_iter()
            .map(|s| (s * self.gain).clamp(-1.0, 1.0))
            .collect();
        Ok(WorkerChunkOutput {
            seq,
            samples_out,
            out_sample_rate: self.model_sample_rate,
            infer_ms: self.infer_delay.as_millis() as u32,
            active_device: self.active_device.clone(),
        })
    }

    fn update_params(&mut self, _params: &RvcVoiceParams) -> Result<(), String> {
        Ok(())
    }

    fn active_device(&self) -> Option<String> {
        Some(self.active_device.clone())
    }

    fn model_sample_rate(&self) -> u32 {
        self.model_sample_rate
    }

    fn shutdown(&mut self) {
        self.shutdown_called = true;
    }
}

// ---------------------------------------------------------------------------
// 独立子进程主循环：kotone.exe __rvc-worker
// ---------------------------------------------------------------------------

/// 处理单条请求，便于进程内与跨进程测试共用。
pub fn handle_worker_request(
    engine: &mut Option<OrtRvcEngine>,
    req: WorkerRequest,
) -> (WorkerResponse, bool) {
    match req {
        WorkerRequest::Init {
            runtime_dir,
            contentvec_path,
            f0_path,
            f0_engine,
            voice_path,
            sample_rate,
            device,
        } => match OrtRvcEngine::load(
            PathBuf::from(runtime_dir).as_path(),
            PathBuf::from(contentvec_path).as_path(),
            PathBuf::from(f0_path).as_path(),
            f0_engine,
            PathBuf::from(voice_path).as_path(),
            sample_rate,
            device,
        ) {
            Ok(loaded) => {
                let dev = loaded.active_device().to_string();
                let sr = loaded.model_sample_rate();
                *engine = Some(loaded);
                (
                    WorkerResponse::Ready {
                        active_device: dev,
                        model_sample_rate: sr,
                    },
                    false,
                )
            }
            Err(message) => (WorkerResponse::Error { message }, false),
        },
        WorkerRequest::UpdateParams { f0_engine, .. } => {
            if let Some(eng) = engine.as_mut() {
                eng.set_f0_engine(f0_engine);
            }
            (WorkerResponse::Ack, false)
        }
        WorkerRequest::InferChunk {
            seq,
            samples_16k,
            pitch_semitones,
            rms_mix_rate,
        } => {
            let Some(eng) = engine.as_mut() else {
                return (
                    WorkerResponse::Error {
                        message: "RVC 推理实例尚未初始化".into(),
                    },
                    false,
                );
            };
            let t0 = Instant::now();
            match eng.infer_chunk(&samples_16k, pitch_semitones, rms_mix_rate) {
                Ok(samples_out) => (
                    WorkerResponse::ChunkResult {
                        seq,
                        samples_out,
                        out_sample_rate: eng.model_sample_rate(),
                        infer_ms: t0.elapsed().as_millis() as u32,
                        active_device: eng.active_device().to_string(),
                    },
                    false,
                ),
                Err(message) => (WorkerResponse::Error { message }, false),
            }
        }
        WorkerRequest::Shutdown => {
            *engine = None;
            (WorkerResponse::Ack, true)
        }
    }
}

/// `kotone.exe __rvc-worker` 子进程入口（不加载 Tauri / sherpa-onnx）。
pub fn worker_main(_args: &[String]) -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut engine: Option<OrtRvcEngine> = None;

    loop {
        let frame = match read_frame(&mut reader) {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                let _ = write_frame(
                    &mut writer,
                    &encode_response(&WorkerResponse::Error { message: e }),
                );
                return 1;
            }
        };

        let req = match decode_request(&frame) {
            Ok(r) => r,
            Err(e) => {
                let _ = write_frame(
                    &mut writer,
                    &encode_response(&WorkerResponse::Error { message: e }),
                );
                continue;
            }
        };

        let (resp, should_exit) = handle_worker_request(&mut engine, req);
        if write_frame(&mut writer, &encode_response(&resp)).is_err() {
            return 1;
        }
        if should_exit {
            break;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_ipc_frames_roundtrip_all_variants() {
        let reqs = vec![
            WorkerRequest::Init {
                runtime_dir: "data/rvc/runtime".into(),
                contentvec_path: "data/rvc/models/vec-768-layer-12.onnx".into(),
                f0_path: "data/rvc/models/fcpe.onnx".into(),
                f0_engine: F0Engine::Fcpe,
                voice_path: "data/rvc/voices/kotone.onnx".into(),
                sample_rate: 40_000,
                device: InferenceDevice::Auto,
            },
            WorkerRequest::UpdateParams {
                pitch_semitones: 3.5,
                rms_mix_rate: 0.65,
                f0_engine: F0Engine::Rmvpe,
            },
            WorkerRequest::InferChunk {
                seq: 42,
                samples_16k: vec![0.1, -0.2, 0.3, 0.0],
                pitch_semitones: -2.0,
                rms_mix_rate: 0.5,
            },
            WorkerRequest::Shutdown,
        ];

        let mut pipe = Vec::new();
        for req in &reqs {
            write_frame(&mut pipe, &encode_request(req)).unwrap();
        }

        let mut cur = std::io::Cursor::new(&pipe);
        for expected in &reqs {
            let raw = read_frame(&mut cur).unwrap().unwrap();
            let decoded = decode_request(&raw).unwrap();
            assert_eq!(&decoded, expected);
        }
        assert!(read_frame(&mut cur).unwrap().is_none());

        let resps = vec![
            WorkerResponse::Ready {
                active_device: "DirectML".into(),
                model_sample_rate: 48_000,
            },
            WorkerResponse::ChunkResult {
                seq: 7,
                samples_out: vec![0.5, -0.5],
                out_sample_rate: 48_000,
                infer_ms: 19,
                active_device: "CPU".into(),
            },
            WorkerResponse::Error {
                message: "onnxruntime missing".into(),
            },
            WorkerResponse::Ack,
        ];

        let mut resp_pipe = Vec::new();
        for resp in &resps {
            write_frame(&mut resp_pipe, &encode_response(resp)).unwrap();
        }
        let mut rcur = std::io::Cursor::new(&resp_pipe);
        for expected in &resps {
            let raw = read_frame(&mut rcur).unwrap().unwrap();
            let decoded = decode_response(&raw).unwrap();
            assert_eq!(&decoded, expected);
        }
    }

    #[test]
    fn worker_request_handler_reports_clean_error_and_shuts_down() {
        let mut engine = None;
        let (resp, exit) = handle_worker_request(
            &mut engine,
            WorkerRequest::InferChunk {
                seq: 1,
                samples_16k: vec![0.0; 1600],
                pitch_semitones: 0.0,
                rms_mix_rate: 0.5,
            },
        );
        assert!(!exit);
        assert!(matches!(resp, WorkerResponse::Error { .. }));

        let (ack, exit2) = handle_worker_request(&mut engine, WorkerRequest::Shutdown);
        assert!(exit2);
        assert_eq!(ack, WorkerResponse::Ack);
    }
}
