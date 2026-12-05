//! One browser session: negotiated [`RTCPeerConnection`], outbound video/audio, HID DataChannel.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch, Mutex, RwLock};
use tracing::{debug, info, warn};
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::MediaEngine;
use webrtc::api::setting_engine::SettingEngine;
use webrtc::api::APIBuilder;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice::mdns::MulticastDnsMode;
use webrtc::ice::udp_network::UDPNetwork;
use webrtc::ice_transport::ice_candidate::RTCIceCandidate;
use webrtc::ice_transport::ice_connection_state::RTCIceConnectionState;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::interceptor::registry::Registry;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use webrtc::rtp_transceiver::rtp_codec::{
    RTCRtpCodecCapability, RTCRtpCodecParameters, RTPCodecType,
};
use webrtc::rtp_transceiver::RTCPFeedback;

use super::config::{parse_udp_port_range, WebRtcConfig};
use super::mdns::{default_mdns_host_name, mdns_mode};
use super::rtp::OpusAudioTrack;
use super::signaling::{ConnectionState, IceCandidate, SdpAnswer, SdpOffer};
use super::video_track::{UniversalVideoTrack, UniversalVideoTrackConfig, VideoCodec};
use crate::audio::OpusFrame;
use crate::error::{AppError, Result};
use crate::hid::datachannel::parse_hid_message;
use crate::hid::input_session::HidInputSession;
use crate::hid::HidController;
use crate::video::codec::{h264_bitstream, h265_bitstream};
use crate::video::pipeline::EncodedVideoFrameReceiver;
use crate::video::types::{BitratePreset, PixelFormat, Resolution, VideoEncoderType};

const MIME_TYPE_H265: &str = "video/H265";
const KEYFRAME_RETRY_LIMIT: u8 = 3;
const KEYFRAME_RETRY_BASE_DELAY: Duration = Duration::from_secs(1);

fn is_allowed_ice_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !ip.is_link_local(),
        IpAddr::V6(ip) => {
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local())
        }
    }
}

#[derive(Debug, Clone)]
pub struct UniversalSessionConfig {
    pub webrtc: WebRtcConfig,
    pub codec: VideoEncoderType,
    pub resolution: Resolution,
    pub input_format: PixelFormat,
    pub bitrate_preset: BitratePreset,
    pub fps: u32,
    pub audio_enabled: bool,
    pub video_sdp_fmtp_line: Option<String>,
}

impl Default for UniversalSessionConfig {
    fn default() -> Self {
        Self {
            webrtc: WebRtcConfig::default(),
            codec: VideoEncoderType::H264,
            resolution: Resolution::HD720,
            input_format: PixelFormat::Mjpeg,
            bitrate_preset: BitratePreset::Balanced,
            fps: 30,
            audio_enabled: false,
            video_sdp_fmtp_line: None,
        }
    }
}

impl UniversalSessionConfig {
    pub fn with_codec(codec: VideoEncoderType) -> Self {
        Self {
            codec,
            ..Default::default()
        }
    }
}

fn encoder_type_to_video_codec(encoder_type: VideoEncoderType) -> VideoCodec {
    match encoder_type {
        VideoEncoderType::H264 => VideoCodec::H264,
        VideoEncoderType::H265 => VideoCodec::H265,
        VideoEncoderType::VP8 => VideoCodec::VP8,
        VideoEncoderType::VP9 => VideoCodec::VP9,
    }
}

pub struct UniversalSession {
    pub(crate) auth_session_id: String,
    pub(crate) auth_session: Option<crate::auth::Session>,
    pub session_id: String,
    codec: VideoEncoderType,
    pc: Arc<RTCPeerConnection>,
    video_track: Arc<UniversalVideoTrack>,
    audio_track: Option<Arc<OpusAudioTrack>>,
    data_channel: Arc<RwLock<Option<Arc<RTCDataChannel>>>>,
    state: Arc<watch::Sender<ConnectionState>>,
    state_rx: watch::Receiver<ConnectionState>,
    ice_candidates: Arc<Mutex<Vec<IceCandidate>>>,
    hid_controller: Option<Arc<HidController>>,
    keyframe_feedback: broadcast::Sender<()>,
    video_receiver_handle: Mutex<Option<tokio::task::JoinHandle<()>>>,
    audio_receiver_handle: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl UniversalSession {
    pub async fn new(
        config: UniversalSessionConfig,
        session_id: String,
        _event_bus: Option<Arc<crate::events::EventBus>>,
    ) -> Result<Self> {
        info!(
            "Creating {} session: {} @ {}x{} (audio={})",
            config.codec,
            session_id,
            config.resolution.width,
            config.resolution.height,
            config.audio_enabled
        );

        let video_codec = encoder_type_to_video_codec(config.codec);
        let track_config = UniversalVideoTrackConfig {
            track_id: format!("video-{}", &session_id[..8.min(session_id.len())]),
            stream_id: "one-kvm-stream".to_string(),
            codec: video_codec,
            resolution: config.resolution,
            bitrate_kbps: config.bitrate_preset.bitrate_kbps(),
            fps: config.fps,
            sdp_fmtp_line: config.video_sdp_fmtp_line.clone(),
        };
        let video_track = Arc::new(UniversalVideoTrack::new(track_config));

        let audio_track = if config.audio_enabled {
            Some(Arc::new(OpusAudioTrack::new(
                &format!("audio-{}", &session_id[..8.min(session_id.len())]),
                "one-kvm-stream",
            )))
        } else {
            None
        };

        let mut media_engine = MediaEngine::default();

        // H265 is not registered by register_default_codecs.
        if config.codec == VideoEncoderType::H265 {
            let video_rtcp_feedback = vec![
                RTCPFeedback {
                    typ: "goog-remb".to_owned(),
                    parameter: "".to_owned(),
                },
                RTCPFeedback {
                    typ: "ccm".to_owned(),
                    parameter: "fir".to_owned(),
                },
                RTCPFeedback {
                    typ: "nack".to_owned(),
                    parameter: "".to_owned(),
                },
                RTCPFeedback {
                    typ: "nack".to_owned(),
                    parameter: "pli".to_owned(),
                },
            ];

            media_engine
                .register_codec(
                    RTCRtpCodecParameters {
                        capability: RTCRtpCodecCapability {
                            mime_type: MIME_TYPE_H265.to_owned(),
                            clock_rate: 90000,
                            channels: 0,
                            sdp_fmtp_line: "level-id=180;profile-id=1;tier-flag=0;tx-mode=SRST"
                                .to_owned(),
                            rtcp_feedback: video_rtcp_feedback.clone(),
                        },
                        payload_type: 49,
                        ..Default::default()
                    },
                    RTPCodecType::Video,
                )
                .map_err(|e| {
                    AppError::VideoError(format!("Failed to register H.265 codec: {}", e))
                })?;

            media_engine
                .register_codec(
                    RTCRtpCodecParameters {
                        capability: RTCRtpCodecCapability {
                            mime_type: MIME_TYPE_H265.to_owned(),
                            clock_rate: 90000,
                            channels: 0,
                            sdp_fmtp_line: "level-id=180;profile-id=2;tier-flag=0;tx-mode=SRST"
                                .to_owned(),
                            rtcp_feedback: video_rtcp_feedback,
                        },
                        payload_type: 51,
                        ..Default::default()
                    },
                    RTPCodecType::Video,
                )
                .map_err(|e| {
                    AppError::VideoError(format!(
                        "Failed to register H.265 codec (profile 2): {}",
                        e
                    ))
                })?;

            info!("Registered H.265/HEVC codec for session {}", session_id);
        }

        media_engine
            .register_default_codecs()
            .map_err(|e| AppError::VideoError(format!("Failed to register codecs: {}", e)))?;

        let mut registry = Registry::new();
        registry = register_default_interceptors(registry, &mut media_engine)
            .map_err(|e| AppError::VideoError(format!("Failed to register interceptors: {}", e)))?;

        let mut setting_engine = SettingEngine::default();
        setting_engine.set_ip_filter(Box::new(is_allowed_ice_ip));
        if let Some(range) =
            parse_udp_port_range(config.webrtc.udp_port_range.as_deref().unwrap_or_default())?
        {
            setting_engine.set_udp_network(UDPNetwork::Ephemeral(range));
        }
        let mode = mdns_mode();
        setting_engine.set_ice_multicast_dns_mode(mode);
        if mode == MulticastDnsMode::QueryAndGather {
            setting_engine.set_multicast_dns_host_name(default_mdns_host_name(&session_id));
        }
        info!("WebRTC mDNS mode: {:?} (session {})", mode, session_id);

        let api = APIBuilder::new()
            .with_setting_engine(setting_engine)
            .with_media_engine(media_engine)
            .with_interceptor_registry(registry)
            .build();

        let mut ice_servers = vec![];
        for stun_url in &config.webrtc.stun_servers {
            ice_servers.push(RTCIceServer {
                urls: vec![stun_url.clone()],
                ..Default::default()
            });
        }
        for turn in &config.webrtc.turn_servers {
            // Skip TURN servers without credentials (webrtc-rs requires them)
            if turn.username.is_empty() || turn.credential.is_empty() {
                warn!(
                    "Skipping TURN server {:?} - credentials required but missing",
                    turn.urls
                );
                continue;
            }
            ice_servers.push(RTCIceServer {
                urls: turn.urls.clone(),
                username: turn.username.clone(),
                credential: turn.credential.clone(),
            });
        }

        let rtc_config = RTCConfiguration {
            ice_servers,
            ..Default::default()
        };

        let pc = api.new_peer_connection(rtc_config).await.map_err(|e| {
            AppError::VideoError(format!("Failed to create peer connection: {}", e))
        })?;

        let pc = Arc::new(pc);

        let video_sender = pc
            .add_track(video_track.as_track_local())
            .await
            .map_err(|e| AppError::VideoError(format!("Failed to add video track: {}", e)))?;

        // RTCP feedback is advertised in SDP, but it only reaches the
        // application while the sender is actively drained. Forward PLI/FIR
        // to the shared encoder so a client that missed an IDR can recover.
        let (keyframe_feedback, _) = broadcast::channel(8);
        let keyframe_feedback_tx = keyframe_feedback.clone();
        let rtcp_session_id = session_id.clone();
        tokio::spawn(async move {
            loop {
                let (packets, _) = match video_sender.read_rtcp().await {
                    Ok(value) => value,
                    Err(error) => {
                        debug!(
                            "RTCP reader stopped for session {}: {}",
                            rtcp_session_id, error
                        );
                        break;
                    }
                };
                if packets.iter().any(|packet| {
                    packet
                        .as_any()
                        .downcast_ref::<PictureLossIndication>()
                        .is_some()
                        || packet.as_any().downcast_ref::<FullIntraRequest>().is_some()
                }) {
                    info!(
                        "RTCP PLI/FIR requested a keyframe for session {}",
                        rtcp_session_id
                    );
                    let _ = keyframe_feedback_tx.send(());
                }
            }
        });

        info!(
            "{} video track added to peer connection (session {})",
            config.codec, session_id
        );

        if let Some(ref audio) = audio_track {
            pc.add_track(audio.as_track_local())
                .await
                .map_err(|e| AppError::AudioError(format!("Failed to add audio track: {}", e)))?;
            info!(
                "Opus audio track added to peer connection (session {})",
                session_id
            );
        }

        let (state_tx, state_rx) = watch::channel(ConnectionState::New);

        let session = Self {
            auth_session_id: String::new(),
            auth_session: None,
            session_id,
            codec: config.codec,
            pc,
            video_track,
            audio_track,
            data_channel: Arc::new(RwLock::new(None)),
            state: Arc::new(state_tx),
            state_rx,
            ice_candidates: Arc::new(Mutex::new(vec![])),
            hid_controller: None,
            keyframe_feedback,
            video_receiver_handle: Mutex::new(None),
            audio_receiver_handle: Mutex::new(None),
        };

        session.setup_event_handlers().await;

        Ok(session)
    }

    async fn setup_event_handlers(&self) {
        let state = self.state.clone();
        let session_id = self.session_id.clone();
        let codec = self.codec;
        self.pc
            .on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
                let state = state.clone();
                let session_id = session_id.clone();

                Box::pin(async move {
                    let new_state = match s {
                        RTCPeerConnectionState::New => ConnectionState::New,
                        RTCPeerConnectionState::Connecting => ConnectionState::Connecting,
                        RTCPeerConnectionState::Connected => ConnectionState::Connected,
                        RTCPeerConnectionState::Disconnected => ConnectionState::Disconnected,
                        RTCPeerConnectionState::Failed => ConnectionState::Failed,
                        RTCPeerConnectionState::Closed => ConnectionState::Closed,
                        _ => return,
                    };

                    info!("{} session {} state: {}", codec, session_id, new_state);
                    if matches!(
                        (*state.borrow(), new_state),
                        (
                            ConnectionState::Connected,
                            ConnectionState::New | ConnectionState::Connecting
                        )
                    ) {
                        return;
                    }
                    let _ = state.send(new_state);
                })
            }));

        let state_for_ice = self.state.clone();
        let session_id_ice = self.session_id.clone();
        self.pc
            .on_ice_connection_state_change(Box::new(move |ice_state| {
                let state = state_for_ice.clone();
                let session_id = session_id_ice.clone();
                Box::pin(async move {
                    info!(
                        "[ICE] Session {} connection state: {:?}",
                        session_id, ice_state
                    );

                    let new_state = match ice_state {
                        RTCIceConnectionState::Connected | RTCIceConnectionState::Completed => {
                            ConnectionState::Connected
                        }
                        RTCIceConnectionState::Disconnected => ConnectionState::Disconnected,
                        RTCIceConnectionState::Failed => ConnectionState::Failed,
                        RTCIceConnectionState::Closed => ConnectionState::Closed,
                        _ => return,
                    };

                    let _ = state.send(new_state);
                })
            }));

        let ice_candidates = self.ice_candidates.clone();
        self.pc
            .on_ice_candidate(Box::new(move |candidate: Option<RTCIceCandidate>| {
                let ice_candidates = ice_candidates.clone();

                Box::pin(async move {
                    if let Some(c) = candidate {
                        let candidate_json = c.to_json().ok();
                        let candidate_str = candidate_json
                            .as_ref()
                            .map(|j| j.candidate.clone())
                            .unwrap_or_default();
                        let candidate = IceCandidate {
                            candidate: candidate_str,
                            sdp_mid: candidate_json.as_ref().and_then(|j| j.sdp_mid.clone()),
                            sdp_mline_index: candidate_json
                                .as_ref()
                                .and_then(|j| j.sdp_mline_index),
                            username_fragment: candidate_json
                                .as_ref()
                                .and_then(|j| j.username_fragment.clone()),
                        };

                        let mut candidates = ice_candidates.lock().await;
                        candidates.push(candidate.clone());
                        drop(candidates);
                    }
                })
            }));

        let data_channel = self.data_channel.clone();
        self.pc
            .on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
                let data_channel = data_channel.clone();

                Box::pin(async move {
                    info!("Data channel opened: {}", dc.label());
                    *data_channel.write().await = Some(dc.clone());

                    dc.on_message(Box::new(move |msg: DataChannelMessage| {
                        debug!("DataChannel message: {} bytes", msg.data.len());
                        Box::pin(async {})
                    }));
                })
            }));
    }

    pub fn set_hid_controller(&mut self, hid: Arc<HidController>) {
        let hid_clone = hid.clone();
        let auth = self.auth_session.clone();
        let data_channel = self.data_channel.clone();

        self.pc
            .on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
                let data_channel = data_channel.clone();
                let hid = hid_clone.clone();
                let auth = auth.clone();

                Box::pin(async move {
                    info!("Data channel with HID support: {}", dc.label());
                    *data_channel.write().await = Some(dc.clone());

                    let input = Arc::new(HidInputSession::default());
                    let close_input = input.clone();
                    let close_hid = hid.clone();
                    dc.on_close(Box::new(move || {
                        let input = close_input.clone();
                        let hid = close_hid.clone();
                        Box::pin(async move {
                            if let Err(error) = input.close(hid.as_ref()).await {
                                warn!("HID release on data channel close failed: {}", error);
                            }
                        })
                    }));
                    let failed_channel = Arc::downgrade(&dc);
                    dc.on_message(Box::new(move |msg: DataChannelMessage| {
                        let hid = hid.clone();
                        let auth = auth.clone();
                        let input = input.clone();
                        let failed_channel = failed_channel.clone();
                        // webrtc 0.17.2 awaits this future before reading the next
                        // message. Preserve order into the controller's FIFO.
                        Box::pin(async move {
                            if auth.as_ref().is_some_and(|session| session.is_expired()) {
                                return;
                            }
                            if let Some(event) = parse_hid_message(&msg.data) {
                                if let Err(error) = input.dispatch(hid.as_ref(), event).await {
                                    warn!("HID data channel admission failed: {}", error);
                                    if let Some(channel) = failed_channel.upgrade() {
                                        let _ = channel.send(&bytes::Bytes::from_static(&[0x01])).await;
                                    }
                                }
                            }
                        })
                    }));
                })
            }));

        self.hid_controller = Some(hid);
    }

    pub async fn create_data_channel(&self, label: &str) -> Result<()> {
        let dc = self
            .pc
            .create_data_channel(label, None)
            .await
            .map_err(|e| AppError::VideoError(format!("Failed to create data channel: {}", e)))?;

        *self.data_channel.write().await = Some(dc);
        info!("Data channel '{}' created", label);

        Ok(())
    }

    /// `on_connected` runs once ICE is up (e.g. request a keyframe).
    pub async fn start_from_video_pipeline(
        &self,
        mut frame_rx: EncodedVideoFrameReceiver,
        request_keyframe: Arc<dyn Fn() + Send + Sync + 'static>,
    ) {
        if let Some(handle) = self.video_receiver_handle.lock().await.take() {
            handle.abort();
        }
        info!(
            "Starting {} session {} with shared encoder",
            self.codec, self.session_id
        );

        let video_track = self.video_track.clone();
        let mut state_rx = self.state_rx.clone();
        let session_id = self.session_id.clone();
        let expected_codec = self.codec;
        let mut keyframe_feedback = self.keyframe_feedback.subscribe();

        let handle = tokio::spawn(async move {
            info!(
                "Video receiver waiting for connection for session {}",
                session_id
            );

            loop {
                let current_state = *state_rx.borrow();
                if current_state == ConnectionState::Connected {
                    break;
                }
                if matches!(
                    current_state,
                    ConnectionState::Closed | ConnectionState::Failed
                ) {
                    info!("Session {} closed before connecting", session_id);
                    return;
                }
                if state_rx.changed().await.is_err() {
                    return;
                }
            }

            info!(
                "Video receiver started for session {} (ICE connected)",
                session_id
            );

            request_keyframe();
            let mut waiting_for_keyframe = true;
            let mut last_sequence: Option<u64> = None;
            let mut keyframe_requests = 1u8;
            let mut next_keyframe_retry = Instant::now() + KEYFRAME_RETRY_BASE_DELAY;

            let mut frames_sent: u64 = 0;

            loop {
                tokio::select! {
                    biased;

                    result = state_rx.changed() => {
                        if result.is_err() {
                            break;
                        }
                        let state = *state_rx.borrow();
                        if matches!(state, ConnectionState::Closed | ConnectionState::Failed | ConnectionState::Disconnected) {
                            info!("Session {} closed, stopping receiver", session_id);
                            break;
                        }
                    }

                    feedback = keyframe_feedback.recv() => {
                        if feedback.is_ok() {
                            request_keyframe();
                            waiting_for_keyframe = true;
                            keyframe_requests = 1;
                            next_keyframe_retry =
                                Instant::now() + KEYFRAME_RETRY_BASE_DELAY;
                        }
                    }

                    result = frame_rx.recv() => {
                        let encoded_frame = match result {
                            Some(frame) => frame,
                            None => {
                                info!("Video frame channel closed for session {}", session_id);
                                break;
                            }
                        };

                        let frame_codec = encoded_frame.codec;

                        if frame_codec != expected_codec {
                            continue;
                        }

                        let mut gap_detected = false;
                        if let Some(prev) = last_sequence {
                            if encoded_frame.sequence > prev.saturating_add(1) {
                                gap_detected = true;
                            }
                        }

                        if waiting_for_keyframe || gap_detected {
                            if encoded_frame.is_keyframe {
                                waiting_for_keyframe = false;
                                keyframe_requests = 0;
                            } else {
                                if gap_detected && !waiting_for_keyframe {
                                    waiting_for_keyframe = true;
                                    keyframe_requests = 0;
                                    next_keyframe_retry = Instant::now();
                                }

                                let forward_parameter_frame = waiting_for_keyframe
                                    && match expected_codec {
                                        VideoEncoderType::H264 => h264_bitstream::has_sps_pps(
                                            encoded_frame.data.as_ref(),
                                        ),
                                        VideoEncoderType::H265 => h265_bitstream::has_vps_sps_pps(
                                            encoded_frame.data.as_ref(),
                                        ),
                                        _ => false,
                                    };

                                let now = Instant::now();
                                if keyframe_requests < KEYFRAME_RETRY_LIMIT
                                    && now >= next_keyframe_retry
                                {
                                    request_keyframe();
                                    keyframe_requests += 1;
                                    let backoff = 1u32 << (keyframe_requests - 1);
                                    next_keyframe_retry = now + KEYFRAME_RETRY_BASE_DELAY * backoff;
                                    if keyframe_requests == KEYFRAME_RETRY_LIMIT {
                                        warn!(
                                            "Session {} exhausted keyframe retry budget; waiting for the encoder's next natural keyframe",
                                            session_id
                                        );
                                    }
                                }
                                if !forward_parameter_frame {
                                    continue;
                                }
                            }
                        }

                        let send_result = video_track
                            .write_frame_bytes_at(
                                encoded_frame.data.clone(),
                                encoded_frame.is_keyframe,
                                Some(encoded_frame.pts_ms),
                            )
                            .await;
                        frame_rx.record_send(send_result.is_ok());
                        match send_result {
                            Ok(()) => {
                                frames_sent += 1;
                                last_sequence = Some(encoded_frame.sequence);
                            }
                            Err(e) => {
                                warn!(
                                    "Session {} failed to write video frame: sequence={}, keyframe={}, bytes={}, error={}",
                                    session_id,
                                    encoded_frame.sequence,
                                    encoded_frame.is_keyframe,
                                    encoded_frame.data.len(),
                                    e
                                );
                            }
                        }
                    }
                }
            }

            info!(
                "Video receiver stopped for session {} (sent {} frames)",
                session_id, frames_sent
            );
        });

        {
            let mut guard = self.video_receiver_handle.lock().await;
            if let Some(old) = guard.take() {
                old.abort();
            }
            *guard = Some(handle);
        }
    }

    pub async fn start_audio_from_opus(
        &self,
        mut opus_rx: tokio::sync::mpsc::Receiver<std::sync::Arc<OpusFrame>>,
    ) {
        let audio_track = match &self.audio_track {
            Some(track) => track.clone(),
            None => {
                debug!("Audio track not enabled for session {}", self.session_id);
                return;
            }
        };

        info!("Starting audio receiver for session {}", self.session_id);

        let mut state_rx = self.state_rx.clone();
        let session_id = self.session_id.clone();

        let handle = tokio::spawn(async move {
            loop {
                let current_state = *state_rx.borrow();
                if current_state == ConnectionState::Connected {
                    break;
                }
                if matches!(
                    current_state,
                    ConnectionState::Closed | ConnectionState::Failed
                ) {
                    info!("Session {} closed before audio could start", session_id);
                    return;
                }
                if state_rx.changed().await.is_err() {
                    return;
                }
            }

            info!(
                "Audio receiver started for session {} (ICE connected)",
                session_id
            );

            let mut packets_sent: u64 = 0;

            loop {
                tokio::select! {
                    biased;

                    result = state_rx.changed() => {
                        if result.is_err() {
                            break;
                        }
                        let state = *state_rx.borrow();
                        if matches!(state, ConnectionState::Closed | ConnectionState::Failed | ConnectionState::Disconnected) {
                            info!("Session {} closed, stopping audio receiver", session_id);
                            break;
                        }
                    }

                    result = opus_rx.recv() => {
                        let opus_frame = match result {
                            Some(frame) => frame,
                            None => {
                                info!("Opus mpsc closed for session {}", session_id);
                                break;
                            }
                        };

                        let samples = 960u32;
                        if let Err(e) = audio_track.write_packet(&opus_frame.data, samples).await {
                            if packets_sent.is_multiple_of(100) {
                                debug!("Failed to write audio packet: {}", e);
                            }
                        } else {
                            packets_sent += 1;
                        }
                    }
                }
            }

            info!(
                "Audio receiver stopped for session {} (sent {} packets)",
                session_id, packets_sent
            );
        });

        {
            let mut guard = self.audio_receiver_handle.lock().await;
            if let Some(old) = guard.take() {
                old.abort();
            }
            *guard = Some(handle);
        }
    }

    pub fn has_audio(&self) -> bool {
        self.audio_track.is_some()
    }

    pub fn codec(&self) -> VideoEncoderType {
        self.codec
    }

    pub async fn handle_offer(&self, offer: SdpOffer) -> Result<SdpAnswer> {
        if self.codec == VideoEncoderType::H265 {
            let has_h265 = offer.sdp.to_lowercase().contains("h265")
                || offer.sdp.to_lowercase().contains("hevc");
            info!(
                "[SDP] Session {} offer contains H.265: {}",
                self.session_id, has_h265
            );
            if !has_h265 {
                warn!("[SDP] Browser offer does not include H.265 codec! Session may fail.");
            }
        }

        let sdp = RTCSessionDescription::offer(offer.sdp)
            .map_err(|e| AppError::VideoError(format!("Invalid SDP offer: {}", e)))?;

        self.pc.set_remote_description(sdp).await.map_err(|e| {
            AppError::VideoError(format!("Failed to set remote description: {}", e))
        })?;

        let answer = self
            .pc
            .create_answer(None)
            .await
            .map_err(|e| AppError::VideoError(format!("Failed to create answer: {}", e)))?;

        if self.codec == VideoEncoderType::H265 {
            let has_h265 = answer.sdp.to_lowercase().contains("h265")
                || answer.sdp.to_lowercase().contains("hevc");
            info!(
                "[SDP] Session {} answer contains H.265: {}",
                self.session_id, has_h265
            );
            if !has_h265 {
                warn!("[SDP] Answer does not include H.265! Codec negotiation may have failed.");
            }
        }

        self.pc
            .set_local_description(answer.clone())
            .await
            .map_err(|e| AppError::VideoError(format!("Failed to set local description: {}", e)))?;

        tokio::time::sleep(Duration::from_millis(500)).await;
        let candidates = self.ice_candidates.lock().await.clone();

        Ok(SdpAnswer::with_candidates(answer.sdp, candidates))
    }

    pub async fn add_ice_candidate(&self, candidate: IceCandidate) -> Result<()> {
        use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;

        let init = RTCIceCandidateInit {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: candidate.sdp_mline_index,
            username_fragment: candidate.username_fragment,
        };

        if let Err(e) = self.pc.add_ice_candidate(init).await {
            warn!(
                "[ICE] Session {} failed to add remote candidate: {}",
                self.session_id, e
            );
            return Err(AppError::VideoError(format!(
                "Failed to add ICE candidate: {}",
                e
            )));
        }

        Ok(())
    }

    pub fn state(&self) -> ConnectionState {
        *self.state_rx.borrow()
    }

    pub fn state_watch(&self) -> watch::Receiver<ConnectionState> {
        self.state_rx.clone()
    }

    pub async fn close(&self) -> Result<()> {
        if let Some(handle) = self.video_receiver_handle.lock().await.take() {
            handle.abort();
        }

        if let Some(handle) = self.audio_receiver_handle.lock().await.take() {
            handle.abort();
        }

        if let Err(e) = self.pc.close().await {
            let error = e.to_string();
            if error.contains("mpsc send: channel closed") {
                debug!(
                    "{} session {} peer connection was already closed: {}",
                    self.codec, self.session_id, error
                );
            } else {
                return Err(AppError::VideoError(format!(
                    "Failed to close peer connection: {}",
                    error
                )));
            }
        }

        let _ = self.state.send(ConnectionState::Closed);

        info!("{} session {} closed", self.codec, self.session_id);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct UniversalSessionInfo {
    pub session_id: String,
    pub codec: VideoEncoderType,
    pub created_at: std::time::Instant,
    pub state: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_universal_session_config_default() {
        let config = UniversalSessionConfig::default();
        assert_eq!(config.codec, VideoEncoderType::H264);
        assert_eq!(config.resolution, Resolution::HD720);
    }

    #[test]
    fn test_encoder_type_to_video_codec() {
        assert_eq!(
            encoder_type_to_video_codec(VideoEncoderType::H264),
            VideoCodec::H264
        );
        assert_eq!(
            encoder_type_to_video_codec(VideoEncoderType::H265),
            VideoCodec::H265
        );
        assert_eq!(
            encoder_type_to_video_codec(VideoEncoderType::VP8),
            VideoCodec::VP8
        );
        assert_eq!(
            encoder_type_to_video_codec(VideoEncoderType::VP9),
            VideoCodec::VP9
        );
    }

    #[test]
    fn test_ice_ip_filter_excludes_link_local_ipv4() {
        assert!(!is_allowed_ice_ip("169.254.44.156".parse().unwrap()));
        assert!(!is_allowed_ice_ip("169.254.228.140".parse().unwrap()));
        assert!(is_allowed_ice_ip("192.168.10.9".parse().unwrap()));
        assert!(is_allowed_ice_ip("10.0.0.5".parse().unwrap()));
    }

    #[test]
    fn test_ice_ip_filter_excludes_local_ipv6() {
        assert!(!is_allowed_ice_ip("::1".parse().unwrap()));
        assert!(!is_allowed_ice_ip("::".parse().unwrap()));
        assert!(!is_allowed_ice_ip(
            "fe80::3fb1:b28d:a3b0:d160".parse().unwrap()
        ));
        assert!(!is_allowed_ice_ip("fc00::1".parse().unwrap()));
        assert!(is_allowed_ice_ip("2001:4860:4860::8888".parse().unwrap()));
    }
}
