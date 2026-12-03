//! Authenticated WebSocket delivery of H.264 Annex-B access units.
//!
//! Each binary message contains one flags byte (bit 0 marks a keyframe),
//! an i64 PTS in milliseconds, a u64 sequence number, and the access unit.
//! Both integers use big-endian byte order.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::StatusCode,
    response::Response,
    Extension,
};
use serde::Deserialize;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::auth::Session;
use crate::config::StreamMode;
use crate::state::AppState;
use crate::video::codec::{registry::VideoEncoderType, VideoCodecType};

const FRAME_HEADER_LEN: usize = 17;
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
const KEYFRAME_REQUEST_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum VideoCommand {
    Keyframe,
}

pub async fn video_ws_handler(
    Extension(session): Extension<Session>,
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
) -> std::result::Result<Response, StatusCode> {
    if state.stream_manager.current_mode().await != StreamMode::WebRTC
        || state.stream_manager.current_video_codec().await != VideoCodecType::H264
    {
        return Err(StatusCode::CONFLICT);
    }
    Ok(ws
        .max_message_size(1024)
        .max_frame_size(1024)
        .on_upgrade(move |socket| async move {
            session.run_until_ended(stream_h264(socket, state)).await;
        }))
}

async fn stream_h264(mut socket: WebSocket, state: Arc<AppState>) {
    let Some(mut frames) = state.stream_manager.subscribe_encoded_frames().await else {
        return;
    };
    let _ = state.stream_manager.request_keyframe().await;
    let mut last_request = Instant::now();

    loop {
        tokio::select! {
            frame = frames.recv() => {
                let Some(frame) = frame else { break };
                if frame.codec != VideoEncoderType::H264 {
                    break;
                }
                let mut buffer = Vec::with_capacity(FRAME_HEADER_LEN + frame.data.len());
                buffer.push(u8::from(frame.is_keyframe));
                buffer.extend_from_slice(&frame.pts_ms.to_be_bytes());
                buffer.extend_from_slice(&frame.sequence.to_be_bytes());
                buffer.extend_from_slice(&frame.data);
                let send = socket.send(Message::Binary(buffer.into()));
                if !matches!(tokio::time::timeout(SEND_TIMEOUT, send).await, Ok(Ok(()))) {
                    break;
                }
            }
            message = socket.recv() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        if last_request.elapsed() >= KEYFRAME_REQUEST_INTERVAL
                            && matches!(serde_json::from_str(&text), Ok(VideoCommand::Keyframe))
                        {
                            last_request = Instant::now();
                            let _ = state.stream_manager.request_keyframe().await;
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }
}
