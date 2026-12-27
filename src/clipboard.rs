//! Device-side OneClip clipboard bridge.
//!
//! Speaks the ACMP/Linkrd text clipboard protocol over `/dev/ttyGS0` (the
//! gadget side of the CDC ACM function) and exposes the latest target
//! clipboard plus a synchronous "write target clipboard" operation to the
//! web API.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use oneclip_protocol::framing::{write_frame, FrameReader};
use oneclip_protocol::{
    clipboard_changed::State, clipboard_set_response::Result as SetResult, envelope::Payload,
    error, hello, text_content, ClipboardChanged, ClipboardSetResponse, Envelope, ErrorCode,
    MessageRef, Ping, Pong, ProtocolError, HELLO_MAX_BYTES, MAX_CLIPBOARD_BYTES, MAX_FRAME_BYTES,
    PROTOCOL_MAJOR, CONTENT_OVERHEAD, TEXT_MIME, WATCH_TEXT, WRITE_TEXT,
};
use prost::Message;
use serde::Serialize;
use tokio::sync::oneshot;
use uuid::Uuid;

#[cfg(unix)]
use serialport::SerialPort;

#[cfg(unix)]
const SERIAL_PATH: &str = "/dev/ttyGS0";
#[cfg(unix)]
const SERIAL_BAUD: u32 = 115_200;
const FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const RECONNECT_DELAY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Serialize)]
pub struct ClipboardStatus {
    pub connected: bool,
    pub has_text: bool,
    pub revision: u64,
    pub updated_at_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
struct SharedState {
    connected: bool,
    latest_text: Option<String>,
    revision: u64,
    updated_at_ms: Option<u64>,
    error: Option<String>,
}

enum WorkerCommand {
    SetClipboard {
        text: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

#[derive(Debug)]
struct GateState {
    allow: bool,
    closed: bool,
}

/// Pause gate around gadget rebuilds.
///
/// The vendor RK `f_acm`/`u_serial` implementation can oops in `gs_close()`
/// when `/dev/ttyGS0` is opened or closed while the ACM function is being
/// unbound.  The OTG service pauses the bridge before tearing down a gadget
/// and waits until the worker has dropped its serial handle; it resumes only
/// after the new gadget is bound.
struct BridgeGate {
    state: Mutex<GateState>,
    cv: Condvar,
}

impl BridgeGate {
    fn new() -> Self {
        Self {
            state: Mutex::new(GateState {
                allow: true,
                closed: true,
            }),
            cv: Condvar::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn allowed(&self) -> bool {
        self.lock().allow
    }

    fn enter_activity(&self) {
        let mut state = self.lock();
        while !state.allow {
            state = self
                .cv
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
        state.closed = false;
    }

    fn mark_closed(&self) {
        self.lock().closed = true;
        self.cv.notify_all();
    }

    fn pause(&self) {
        let mut state = self.lock();
        state.allow = false;
        self.cv.notify_all();
        let (state, result) = self
            .cv
            .wait_timeout_while(state, Duration::from_secs(2), |state| !state.closed)
            .unwrap_or_else(|error| error.into_inner());
        if !state.closed || result.timed_out() {
            tracing::warn!("Timed out waiting for OneClip serial bridge to close");
        }
    }

    fn resume(&self) {
        self.lock().allow = true;
        self.cv.notify_all();
    }
}

pub struct ClipboardService {
    state: RwLock<SharedState>,
    command_tx: Mutex<Option<Sender<WorkerCommand>>>,
    started: AtomicBool,
    gate: Arc<BridgeGate>,
}

static SERVICE: OnceLock<Arc<ClipboardService>> = OnceLock::new();

pub fn service() -> &'static Arc<ClipboardService> {
    SERVICE.get_or_init(|| Arc::new(ClipboardService::new()))
}

/// Start the serial protocol worker once (Linux gadget side only).
pub fn start() {
    #[cfg(unix)]
    {
        let svc = service().clone();
        if svc.started.swap(true, Ordering::AcqRel) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        if let Ok(mut guard) = svc.command_tx.lock() {
            *guard = Some(tx);
        }
        let worker_svc = svc.clone();
        if let Err(error) = thread::Builder::new()
            .name("oneclip-bridge".into())
            .spawn(move || worker_loop(worker_svc, rx))
        {
            svc.started.store(false, Ordering::Release);
            tracing::warn!("Failed to start OneClip serial bridge: {error}");
        } else {
            tracing::info!("OneClip serial clipboard bridge started");
        }
    }
}

impl ClipboardService {
    pub fn new() -> Self {
        Self {
            state: RwLock::new(SharedState::default()),
            command_tx: Mutex::new(None),
            started: AtomicBool::new(false),
            gate: Arc::new(BridgeGate::new()),
        }
    }

    /// Stop the worker from opening or holding `/dev/ttyGS0` and wait until it
    /// has closed the port.  Must be called before the USB gadget is torn down.
    pub fn pause_bridge(&self) {
        self.gate.pause();
        self.mark_disconnected(None);
    }

    /// Allow the worker to reopen `/dev/ttyGS0` after the gadget was rebuilt.
    pub fn resume_bridge(&self) {
        self.gate.resume();
    }

    fn read_state(&self) -> std::sync::RwLockReadGuard<'_, SharedState> {
        self.state.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write_state(&self) -> std::sync::RwLockWriteGuard<'_, SharedState> {
        self.state.write().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> ClipboardStatus {
        let state = self.read_state();
        ClipboardStatus {
            connected: state.connected,
            has_text: state.latest_text.is_some(),
            revision: state.revision,
            updated_at_ms: state.updated_at_ms,
            error: state.error.clone(),
        }
    }

    pub fn latest_text(&self) -> Option<String> {
        self.read_state().latest_text.clone()
    }

    pub fn set_error(&self, error: Option<String>) {
        self.write_state().error = error;
    }

    pub fn mark_connected(&self) {
        let mut state = self.write_state();
        state.connected = true;
        state.error = None;
    }

    pub fn mark_disconnected(&self, error: Option<String>) {
        let was_connected = {
            let mut state = self.write_state();
            let was_connected = state.connected;
            state.connected = false;
            if let Some(error) = error {
                state.error = Some(error);
            }
            was_connected
        };
        if was_connected {
            let reason = self
                .read_state()
                .error
                .clone()
                .unwrap_or_else(|| "session closed".to_string());
            tracing::info!("OneClip session disconnected: {reason}");
        }
    }

    fn reset_target_state(&self) {
        let mut state = self.write_state();
        state.latest_text = None;
        state.revision = 0;
        state.updated_at_ms = None;
    }

    fn update_from_changed(&self, changed: &ClipboardChanged) {
        let (revision, text_len, has_text) = {
            let mut state = self.write_state();
            state.revision = changed.revision;
            state.updated_at_ms = Some(now_ms());
            match changed.state.as_ref() {
                Some(State::Content(content)) => {
                    state.latest_text = extract_text(content);
                    if state.latest_text.is_none() {
                        state.error = None;
                    }
                }
                Some(State::Unavailable(protocol_error)) => {
                    state.latest_text = None;
                    if protocol_error.code != ErrorCode::NoText as i32 {
                        state.error = Some(protocol_error.detail.clone());
                    }
                }
                None => {
                    state.latest_text = None;
                }
            }
            (
                state.revision,
                state.latest_text.as_ref().map_or(0, String::len),
                state.latest_text.is_some(),
            )
        };
        tracing::info!(
            "OneClip clipboard updated: revision={revision} has_text={has_text} text_len={text_len}"
        );
    }

    /// Request the target agent to write `text` into the target clipboard.
    pub async fn send_text(&self, text: String) -> Result<(), String> {
        if text.len() > MAX_CLIPBOARD_BYTES {
            return Err("文本超过 1 MiB 限制".to_string());
        }
        if text.contains('\0') {
            return Err("文本包含不受支持的 NUL 字符".to_string());
        }
        if !self.read_state().connected {
            return Err("OneClip 未连接".to_string());
        }
        let tx = self
            .command_tx
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .ok_or_else(|| "OneClip 桥接服务未启动".to_string())?;
        let (reply_tx, reply_rx) = oneshot::channel();
        tx.send(WorkerCommand::SetClipboard {
            text,
            reply: reply_tx,
        })
        .map_err(|_| "OneClip 桥接工作线程已退出".to_string())?;
        match tokio::time::timeout(Duration::from_secs(10), reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("OneClip 未返回写入结果".to_string()),
            Err(_) => Err("等待 OneClip 写入确认超时".to_string()),
        }
    }
}

impl Default for ClipboardService {
    fn default() -> Self {
        Self::new()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

fn extract_text(content: &oneclip_protocol::ClipboardContent) -> Option<String> {
    let reps = &content.representations;
    if reps.len() != 1 {
        return None;
    }
    let rep = &reps[0];
    if rep.mime_type != TEXT_MIME || rep.data.len() > MAX_CLIPBOARD_BYTES {
        return None;
    }
    let text = std::str::from_utf8(&rep.data).ok()?;
    if text.contains('\0') {
        return None;
    }
    Some(text.to_owned())
}

fn protocol_error_text(error: &ProtocolError) -> String {
    let name = ErrorCode::try_from(error.code)
        .map(|code| code.as_str_name())
        .unwrap_or("ERROR_CODE_UNSPECIFIED");
    if error.detail.is_empty() {
        name.to_string()
    } else {
        format!("{name}: {}", error.detail)
    }
}

#[cfg(unix)]
struct Peer {
    id: Vec<u8>,
    max_frame: usize,
    max_text: usize,
    write_text: bool,
    hello: oneclip_protocol::Hello,
}

#[cfg(unix)]
struct PeerSession {
    id: Vec<u8>,
    next_message: u64,
    peer: Option<Peer>,
    highest_received: u64,
    pending_set: Option<(u64, oneshot::Sender<Result<(), String>>)>,
    pending_ping: Option<u64>,
}

#[cfg(unix)]
impl PeerSession {
    fn new() -> Result<Self, String> {
        let id = Uuid::new_v4().as_bytes().to_vec();
        Ok(Self {
            id,
            next_message: 2,
            peer: None,
            highest_received: 0,
            pending_set: None,
            pending_ping: None,
        })
    }

    fn hello_envelope(&self) -> Envelope {
        Envelope {
            protocol_major: PROTOCOL_MAJOR,
            session_id: self.id.clone(),
            message_id: 1,
            reply_to: None,
            payload: Some(Payload::Hello(hello())),
        }
    }

    fn max_send_bytes(&self) -> usize {
        self.peer
            .as_ref()
            .map(|peer| peer.max_frame.min(MAX_FRAME_BYTES))
            .unwrap_or(HELLO_MAX_BYTES)
    }

    fn next_envelope(
        &mut self,
        payload: Payload,
        reply_to: Option<MessageRef>,
    ) -> Result<Envelope, String> {
        let message_id = self.next_message;
        self.next_message = self
            .next_message
            .checked_add(1)
            .ok_or_else(|| "protocol message counter exhausted".to_string())?;
        Ok(Envelope {
            protocol_major: PROTOCOL_MAJOR,
            session_id: self.id.clone(),
            message_id,
            reply_to,
            payload: Some(payload),
        })
    }

    fn fail_pending(&mut self, message: &str) {
        if let Some((_, tx)) = self.pending_set.take() {
            let _ = tx.send(Err(message.to_string()));
        }
    }
}

#[cfg(unix)]
fn open_serial() -> Result<(Box<dyn SerialPort>, Box<dyn SerialPort>), String> {
    let port = serialport::new(SERIAL_PATH, SERIAL_BAUD)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .flow_control(serialport::FlowControl::None)
        .timeout(Duration::from_millis(50))
        .open()
        .map_err(|error| format!("cannot open {SERIAL_PATH}: {error}"))?;
    let mut reader = port
        .try_clone()
        .map_err(|error| format!("cannot clone {SERIAL_PATH}: {error}"))?;
    reader
        .set_timeout(Duration::from_millis(50))
        .map_err(|error| format!("cannot set timeout on {SERIAL_PATH}: {error}"))?;
    Ok((port, reader))
}

#[cfg(unix)]
fn worker_loop(service: Arc<ClipboardService>, command_rx: Receiver<WorkerCommand>) {
    let mut last_reported: Option<String> = None;
    let gate = service.gate.clone();
    loop {
        gate.enter_activity();
        match open_serial() {
            Ok((mut writer, reader)) => {
                last_reported = None;
                service.set_error(None);
                let outcome =
                    run_serial_session(&service, &mut writer, reader, &command_rx, &gate);
                drop(writer);
                gate.mark_closed();
                match outcome {
                    Err(error) => {
                        tracing::debug!("OneClip serial session ended: {error}");
                        if last_reported.as_deref() != Some(error.as_str()) {
                            last_reported = Some(error.clone());
                        }
                        service.mark_disconnected(Some(error));
                    }
                    Ok(()) => service.mark_disconnected(None),
                }
            }
            Err(error) => {
                gate.mark_closed();
                service.mark_disconnected(Some(error.clone()));
                if last_reported.as_deref() != Some(error.as_str()) {
                    tracing::debug!("Waiting for OneClip serial port: {error}");
                    last_reported = Some(error);
                }
            }
        }
        match command_rx.recv_timeout(RECONNECT_DELAY) {
            Ok(WorkerCommand::SetClipboard { reply, .. }) => {
                let _ = reply.send(Err("OneClip 未连接".to_string()));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(unix)]
fn run_serial_session(
    service: &ClipboardService,
    writer: &mut Box<dyn SerialPort>,
    reader: Box<dyn SerialPort>,
    command_rx: &Receiver<WorkerCommand>,
    gate: &Arc<BridgeGate>,
) -> Result<(), String> {
    let mut frames = FrameReader::new(reader, HELLO_MAX_BYTES, FRAME_TIMEOUT);
    let mut session: Option<PeerSession> = None;
    let mut first_frame = true;
    let mut last_ping = Instant::now();
    let mut ping_started: Option<Instant> = None;
    const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
    const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(15);

    loop {
        if !gate.allowed() {
            if let Some(session) = session.as_mut() {
                session.fail_pending("OneClip 连接已重置");
            }
            return Ok(());
        }
        match frames.poll() {
            Ok(Some(message)) => {
                if first_frame {
                    frames.set_max_bytes(MAX_FRAME_BYTES);
                    first_frame = false;
                }
                let outgoing = match handle_incoming(&mut session, message, service) {
                    Ok(outgoing) => outgoing,
                    Err(error) => {
                        if let Some(session) = session.as_mut() {
                            session.fail_pending("OneClip 协议处理失败");
                        }
                        return Err(error);
                    }
                };
                for envelope in outgoing {
                    let limit = if matches!(envelope.payload, Some(Payload::Hello(_))) {
                        HELLO_MAX_BYTES
                    } else {
                        session
                            .as_ref()
                            .map(PeerSession::max_send_bytes)
                            .unwrap_or(HELLO_MAX_BYTES)
                    };
                    write_frame(writer, &envelope, limit).map_err(|error| {
                        if let Some(session) = session.as_mut() {
                            session.fail_pending("OneClip 串口写入失败");
                        }
                        format!("serial write failed: {error}")
                    })?;
                    if matches!(envelope.payload, Some(Payload::Hello(_))) {
                        service.mark_connected();
                        tracing::info!("OneClip protocol session ready");
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                if let Some(session) = session.as_mut() {
                    session.fail_pending("OneClip 串口连接中断");
                }
                return Err(error.to_string());
            }
        }
        loop {
            match command_rx.try_recv() {
                Ok(WorkerCommand::SetClipboard { text, reply }) => {
                    if let Err(error) =
                        handle_set_clipboard(&mut session, writer, text, reply)
                    {
                        return Err(error);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }

        if let Some(session) = session.as_mut() {
            if session.pending_ping.is_none() {
                ping_started = None;
                if last_ping.elapsed() >= HEARTBEAT_INTERVAL {
                    let envelope = match session.next_envelope(Payload::Ping(Ping {}), None) {
                        Ok(envelope) => envelope,
                        Err(error) => {
                            session.fail_pending("OneClip 心跳发送失败");
                            return Err(error);
                        }
                    };
                    let ping_id = envelope.message_id;
                    if let Err(error) = write_frame(writer, &envelope, session.max_send_bytes()) {
                        session.fail_pending("OneClip 串口写入失败");
                        return Err(format!("serial write failed: {error}"));
                    }
                    session.pending_ping = Some(ping_id);
                    last_ping = Instant::now();
                    ping_started = Some(last_ping);
                }
            } else if ping_started.is_some_and(|start| start.elapsed() >= HEARTBEAT_TIMEOUT) {
                session.fail_pending("OneClip 心跳超时");
                return Err("peer heartbeat timed out".to_string());
            }
        }
    }
}

#[cfg(unix)]
fn handle_incoming(
    session: &mut Option<PeerSession>,
    message: Envelope,
    service: &ClipboardService,
) -> Result<Vec<Envelope>, String> {
    if message.protocol_major != PROTOCOL_MAJOR
        || message.session_id.len() != 16
        || message.session_id.iter().all(|byte| *byte == 0)
        || message.message_id == 0
    {
        return Err("invalid protocol version, session ID or message ID".to_string());
    }
    if message.encoded_len() > MAX_FRAME_BYTES {
        return Err("message exceeds local frame limit".to_string());
    }

    if let Some(Payload::Hello(peer_hello)) = &message.payload {
        if message.reply_to.is_some() || message.encoded_len() > HELLO_MAX_BYTES {
            return Err("invalid Hello envelope".to_string());
        }
        if let Some(existing) = session.as_ref() {
            let same_peer = existing
                .peer
                .as_ref()
                .is_some_and(|peer| peer.id == message.session_id && peer.hello == *peer_hello);
            if same_peer {
                if let Some(existing) = session.as_mut() {
                    existing.highest_received = existing.highest_received.max(message.message_id);
                }
                return Ok(Vec::new());
            }
            if let Some(existing) = session.as_mut() {
                existing.fail_pending("OneClip 会话已重置");
            }
            service.mark_disconnected(None);
            service.reset_target_state();
        }

        let max_frame = peer_hello.max_frame_bytes as usize;
        let max_clipboard = peer_hello.max_clipboard_bytes as usize;
        if !(oneclip_protocol::MIN_FRAME_BYTES..=MAX_FRAME_BYTES).contains(&max_frame)
            || !(1..=MAX_CLIPBOARD_BYTES).contains(&max_clipboard)
            || !peer_hello.capabilities.iter().any(|cap| cap == WATCH_TEXT)
        {
            return Err("unsupported Hello capabilities or limits".to_string());
        }
        let mut new_session = PeerSession::new()?;
        new_session.peer = Some(Peer {
            id: message.session_id.clone(),
            max_frame,
            max_text: max_clipboard.min(max_frame.saturating_sub(CONTENT_OVERHEAD)),
            write_text: peer_hello.capabilities.iter().any(|cap| cap == WRITE_TEXT),
            hello: peer_hello.clone(),
        });
        new_session.highest_received = message.message_id;
        let response = new_session.hello_envelope();
        *session = Some(new_session);
        service.reset_target_state();
        return Ok(vec![response]);
    }

    let Some(session) = session.as_mut() else {
        return Err("business message before Hello".to_string());
    };
    let Some(peer) = session.peer.as_ref() else {
        return Err("Hello did not establish peer".to_string());
    };
    if message.session_id != peer.id {
        return Err("stale peer session".to_string());
    }
    let reference = MessageRef {
        session_id: message.session_id.clone(),
        message_id: message.message_id,
    };
    let payload = message
        .payload
        .ok_or_else(|| "missing or unknown payload".to_string())?;
    if !matches!(
        payload,
        Payload::Pong(_) | Payload::ClipboardSetResponse(_)
    ) && message.reply_to.is_some()
    {
        return Err("unexpected reply_to".to_string());
    }
    if message.message_id <= session.highest_received {
        return Err("replayed message ID".to_string());
    }
    session.highest_received = message.message_id;

    match payload {
        Payload::Ping(_) => {
            let pong = session.next_envelope(Payload::Pong(Pong {}), Some(reference))?;
            Ok(vec![pong])
        }
        Payload::Pong(_) => {
            let expected = session.pending_ping.map(|message_id| MessageRef {
                session_id: session.id.clone(),
                message_id,
            });
            if expected.is_none() || message.reply_to != expected {
                return Err("unexpected Pong correlation".to_string());
            }
            session.pending_ping = None;
            Ok(Vec::new())
        }
        Payload::ClipboardChanged(changed) => {
            service.update_from_changed(&changed);
            Ok(Vec::new())
        }
        Payload::ClipboardSetResponse(response) => {
            let Some((request_id, reply)) = session.pending_set.take() else {
                return Ok(Vec::new());
            };
            let expected = MessageRef {
                session_id: session.id.clone(),
                message_id: request_id,
            };
            if message.reply_to.as_ref() != Some(&expected) {
                let _ = reply.send(Err("OneClip 响应关联不匹配".to_string()));
                return Err("unexpected ClipboardSetResponse correlation".to_string());
            }
            match response.result {
                Some(SetResult::Applied(_)) => {
                    let _ = reply.send(Ok(()));
                }
                Some(SetResult::Error(protocol_error)) => {
                    let _ = reply.send(Err(protocol_error_text(&protocol_error)));
                }
                None => {
                    let _ = reply.send(Err("OneClip 返回空响应".to_string()));
                }
            }
            Ok(Vec::new())
        }
        Payload::ClipboardSetRequest(_) => {
            let response = ClipboardSetResponse {
                result: Some(SetResult::Error(error(
                    ErrorCode::Unsupported,
                    "clipboard writes are handled by the target agent",
                ))),
            };
            let envelope = session.next_envelope(
                Payload::ClipboardSetResponse(response),
                Some(reference),
            )?;
            Ok(vec![envelope])
        }
        Payload::Hello(_) => Err("unexpected Hello".to_string()),
    }
}

#[cfg(unix)]
fn handle_set_clipboard(
    session: &mut Option<PeerSession>,
    writer: &mut Box<dyn SerialPort>,
    text: String,
    reply: oneshot::Sender<Result<(), String>>,
) -> Result<(), String> {
    let Some(session) = session.as_mut() else {
        let _ = reply.send(Err("OneClip 尚未完成握手".to_string()));
        return Ok(());
    };
    let Some(peer) = session.peer.as_ref() else {
        let _ = reply.send(Err("OneClip 尚未完成握手".to_string()));
        return Ok(());
    };
    if !peer.write_text {
        let _ = reply.send(Err("OneClip 未声明写入能力".to_string()));
        return Ok(());
    }
    if text.len() > peer.max_text {
        let _ = reply.send(Err("文本超过 OneClip 协商限制".to_string()));
        return Ok(());
    }
    if session.pending_set.is_some() {
        let _ = reply.send(Err("上一条剪贴板写入尚未确认".to_string()));
        return Ok(());
    }
    let payload = Payload::ClipboardSetRequest(oneclip_protocol::ClipboardSetRequest {
        content: Some(text_content(text)),
    });
    let envelope = match session.next_envelope(payload, None) {
        Ok(envelope) => envelope,
        Err(error) => {
            let _ = reply.send(Err(error));
            return Ok(());
        }
    };
    let request_id = envelope.message_id;
    let limit = session.max_send_bytes();
    if let Err(error) = write_frame(writer, &envelope, limit) {
        let _ = reply.send(Err(format!("OneClip 串口写入失败: {error}")));
        return Err(format!("serial write failed: {error}"));
    }
    session.pending_set = Some((request_id, reply));
    Ok(())
}
