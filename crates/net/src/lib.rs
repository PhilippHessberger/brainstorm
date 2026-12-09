//! Cross-platform local network discovery and live collaboration for Brainstorm.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use brainstorm_core::{
    Camera, CanvasState, MediaAsset, MediaItem, MediaKind, Stroke, StrokeColor, WorldPoint,
};
use serde::{Deserialize, Serialize};

pub const DISCOVERY_PORT: u16 = 47891;
pub const DEFAULT_TCP_PORT: u16 = 47892;
pub const MAX_FRAME_BYTES: usize = 128 * 1024 * 1024;

const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 47, 89);
const BEACON_MAGIC: &str = "brainstorm-lan-v1";
const BEACON_INTERVAL: Duration = Duration::from_millis(1500);
const PEER_TTL: Duration = Duration::from_secs(6);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

static PEER_ID_SEQ: AtomicU32 = AtomicU32::new(1);
static SESSION_ID_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionRequestKind {
    ShareMine,
    NewShared,
    JoinTheirs,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NetStrokePoint {
    pub x: f64,
    pub y: f64,
    pub pressure: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetStroke {
    pub id: u64,
    pub base_width: f64,
    pub color: [f32; 3],
    pub points: Vec<NetStrokePoint>,
}

impl From<&Stroke> for NetStroke {
    fn from(stroke: &Stroke) -> Self {
        Self {
            id: stroke.id,
            base_width: stroke.base_width,
            color: [stroke.color.r, stroke.color.g, stroke.color.b],
            points: stroke
                .points
                .iter()
                .map(|pt| NetStrokePoint {
                    x: pt.pos.x,
                    y: pt.pos.y,
                    pressure: pt.pressure,
                })
                .collect(),
        }
    }
}

impl NetStroke {
    pub fn into_core(self) -> Stroke {
        let mut stroke = Stroke::with_color(
            self.base_width,
            StrokeColor::new(self.color[0], self.color[1], self.color[2]),
        );
        stroke.id = self.id;
        stroke.points.reserve(self.points.len());
        for pt in self.points {
            stroke.push_point(WorldPoint::new(pt.x, pt.y), pt.pressure);
        }
        stroke
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NetMediaKind {
    Image,
    PdfPage { page_index: u32 },
}

impl From<MediaKind> for NetMediaKind {
    fn from(kind: MediaKind) -> Self {
        match kind {
            MediaKind::Image => Self::Image,
            MediaKind::PdfPage { page_index } => Self::PdfPage { page_index },
        }
    }
}

impl From<NetMediaKind> for MediaKind {
    fn from(kind: NetMediaKind) -> Self {
        match kind {
            NetMediaKind::Image => Self::Image,
            NetMediaKind::PdfPage { page_index } => Self::PdfPage { page_index },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetMediaAsset {
    pub id: u64,
    pub mime: String,
    pub data: Vec<u8>,
}

impl From<&MediaAsset> for NetMediaAsset {
    fn from(asset: &MediaAsset) -> Self {
        Self {
            id: asset.id,
            mime: asset.mime.clone(),
            data: asset.data.clone(),
        }
    }
}

impl NetMediaAsset {
    pub fn into_core(self) -> MediaAsset {
        MediaAsset {
            id: self.id,
            mime: self.mime,
            data: self.data,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetMediaItem {
    pub id: u64,
    pub asset_id: u64,
    pub kind: NetMediaKind,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub rotation: f64,
}

impl From<&MediaItem> for NetMediaItem {
    fn from(item: &MediaItem) -> Self {
        Self {
            id: item.id,
            asset_id: item.asset_id,
            kind: item.kind.into(),
            x: item.x,
            y: item.y,
            width: item.width,
            height: item.height,
            rotation: item.rotation,
        }
    }
}

impl NetMediaItem {
    pub fn into_core(self) -> MediaItem {
        MediaItem {
            id: self.id,
            asset_id: self.asset_id,
            kind: self.kind.into(),
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            rotation: self.rotation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardSnapshot {
    pub strokes: Vec<NetStroke>,
    pub media_assets: Vec<NetMediaAsset>,
    pub media_items: Vec<NetMediaItem>,
}

impl BoardSnapshot {
    pub fn from_canvas(state: &CanvasState) -> Self {
        Self {
            strokes: state.strokes_iter().map(NetStroke::from).collect(),
            media_assets: state
                .media_assets()
                .iter()
                .map(NetMediaAsset::from)
                .collect(),
            media_items: state.media_items().iter().map(NetMediaItem::from).collect(),
        }
    }

    pub fn into_canvas(self, camera: Camera) -> CanvasState {
        let strokes = self.strokes.into_iter().map(NetStroke::into_core).collect();
        let media_assets = self
            .media_assets
            .into_iter()
            .map(NetMediaAsset::into_core)
            .collect();
        let media_items = self
            .media_items
            .into_iter()
            .map(NetMediaItem::into_core)
            .collect();
        CanvasState::from_loaded_with_media(strokes, media_assets, media_items, camera)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NetMessage {
    SessionRequest {
        from_peer_id: u32,
        from_name: String,
        kind: SessionRequestKind,
    },
    SessionResponse {
        accepted: bool,
        from_name: String,
        kind: SessionRequestKind,
    },
    BoardSnapshot(BoardSnapshot),
    StrokeAdded(NetStroke),
    StrokesRemoved(Vec<u64>),
    MediaAssetAdded(NetMediaAsset),
    MediaItemsAdded(Vec<NetMediaItem>),
    MediaTransformed(NetMediaItem),
    MediaRemoved(u64),
    BoardCleared,
    CursorMove {
        x: f64,
        y: f64,
        color: [f32; 3],
    },
    Disconnect,
}

pub fn write_frame<W: Write>(stream: &mut W, msg: &NetMessage) -> Result<(), String> {
    let payload = serde_json::to_vec(msg).map_err(|e| format!("JSON serialize error: {e}"))?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(format!(
            "Frame exceeds max size ({} > {} bytes)",
            payload.len(),
            MAX_FRAME_BYTES
        ));
    }
    let len_bytes = (payload.len() as u32).to_be_bytes();
    stream
        .write_all(&len_bytes)
        .map_err(|e| format!("Write frame length error: {e}"))?;
    stream
        .write_all(&payload)
        .map_err(|e| format!("Write frame payload error: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("Flush frame error: {e}"))?;
    Ok(())
}

pub fn read_frame<R: Read>(stream: &mut R) -> Result<NetMessage, String> {
    let mut len_buf = [0_u8; 4];
    stream
        .read_exact(&mut len_buf)
        .map_err(|e| format!("Read frame length error: {e}"))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(format!("Invalid frame size: {len} bytes"));
    }
    let mut buf = vec![0_u8; len];
    stream
        .read_exact(&mut buf)
        .map_err(|e| format!("Read frame payload error: {e}"))?;
    serde_json::from_slice(&buf).map_err(|e| format!("JSON deserialize error: {e}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub peer_id: u32,
    pub name: String,
    pub tcp_addr: SocketAddr,
    pub in_session: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NetEvent {
    IncomingRequest {
        from_name: String,
        kind: SessionRequestKind,
    },
    RequestDeclined {
        by_name: String,
    },
    SessionStarted {
        peer_name: String,
        send_snapshot: bool,
        clear_local: bool,
    },
    MessageReceived(NetMessage),
    PeerDisconnected {
        reason: String,
    },
    Error(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DiscoveryBeacon {
    magic: String,
    peer_id: u32,
    name: String,
    tcp_port: u16,
    in_session: bool,
}

struct PendingIncoming {
    stream: TcpStream,
    from_name: String,
    kind: SessionRequestKind,
}

struct ActiveSession {
    id: u64,
    peer_name: String,
    tx: mpsc::Sender<NetMessage>,
    local_disconnect: Arc<AtomicBool>,
    shutdown_stream: TcpStream,
}

struct SharedState {
    peer_id: u32,
    tcp_port: u16,
    display_name: Mutex<String>,
    in_session: AtomicBool,
    shutdown: AtomicBool,
    peers: Mutex<HashMap<u32, (DiscoveredPeer, Instant)>>,
    pending_incoming: Mutex<Option<PendingIncoming>>,
    active_session: Mutex<Option<ActiveSession>>,
    event_tx: Mutex<mpsc::Sender<NetEvent>>,
}

pub struct NetManager {
    state: Arc<SharedState>,
    event_rx: Mutex<mpsc::Receiver<NetEvent>>,
}

impl NetManager {
    pub fn new(display_name: String) -> Self {
        Self::new_with_discovery(display_name, true)
    }

    pub fn new_with_discovery(display_name: String, enable_udp: bool) -> Self {
        let peer_id = generate_peer_id();
        let (event_tx, event_rx) = mpsc::channel();

        let (listener_opt, tcp_port, bind_err) =
            match TcpListener::bind(("0.0.0.0", DEFAULT_TCP_PORT)) {
                Ok(l) => {
                    let port = l.local_addr().map(|a| a.port()).unwrap_or(DEFAULT_TCP_PORT);
                    (Some(l), port, None)
                }
                Err(_) => match TcpListener::bind(("0.0.0.0", 0)) {
                    Ok(l) => {
                        let port = l.local_addr().map(|a| a.port()).unwrap_or(0);
                        (Some(l), port, None)
                    }
                    Err(e) => (None, 0, Some(format!("TCP listener bind failed: {e}"))),
                },
            };

        let state = Arc::new(SharedState {
            peer_id,
            tcp_port,
            display_name: Mutex::new(display_name),
            in_session: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            peers: Mutex::new(HashMap::new()),
            pending_incoming: Mutex::new(None),
            active_session: Mutex::new(None),
            event_tx: Mutex::new(event_tx),
        });

        if let Some(err) = bind_err {
            emit_event(&state, NetEvent::Error(err));
        }

        if let Some(listener) = listener_opt {
            let state_accept = Arc::clone(&state);
            thread::spawn(move || accept_loop(listener, state_accept));
        }

        if enable_udp {
            let state_udp = Arc::clone(&state);
            thread::spawn(move || discovery_loop(state_udp));
        }

        Self {
            state,
            event_rx: Mutex::new(event_rx),
        }
    }

    pub fn local_peer_id(&self) -> u32 {
        self.state.peer_id
    }

    pub fn local_tcp_port(&self) -> u16 {
        self.state.tcp_port
    }

    pub fn local_addr_display(&self) -> String {
        let Ok(sock) = UdpSocket::bind(("0.0.0.0", 0)) else {
            return "127.0.0.1".to_string();
        };
        if sock.connect("8.8.8.8:80").is_err() {
            return "127.0.0.1".to_string();
        }
        match sock.local_addr() {
            Ok(addr) => addr.ip().to_string(),
            Err(_) => "127.0.0.1".to_string(),
        }
    }

    pub fn set_display_name(&self, name: String) {
        *lock_unpoison(&self.state.display_name) = name;
    }

    pub fn display_name(&self) -> String {
        lock_unpoison(&self.state.display_name).clone()
    }

    pub fn is_connected(&self) -> bool {
        lock_unpoison(&self.state.active_session).is_some()
    }

    pub fn connected_peer_name(&self) -> Option<String> {
        lock_unpoison(&self.state.active_session)
            .as_ref()
            .map(|s| s.peer_name.clone())
    }

    pub fn discovered_peers(&self) -> Vec<DiscoveredPeer> {
        let mut guard = lock_unpoison(&self.state.peers);
        guard.retain(|_, (_, last_seen)| last_seen.elapsed() <= PEER_TTL);
        let mut peers: Vec<DiscoveredPeer> = guard.values().map(|(p, _)| p.clone()).collect();
        peers.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.peer_id.cmp(&b.peer_id)));
        peers
    }

    pub fn send_request(&self, target: SocketAddr, kind: SessionRequestKind) {
        let state = Arc::clone(&self.state);
        thread::spawn(move || {
            if lock_unpoison(&state.active_session).is_some() {
                emit_event(
                    &state,
                    NetEvent::Error("Bereits in einer aktiven Sitzung".to_string()),
                );
                return;
            }

            let mut stream = match TcpStream::connect_timeout(&target, CONNECT_TIMEOUT) {
                Ok(s) => s,
                Err(e) => {
                    emit_event(
                        &state,
                        NetEvent::Error(format!("Verbindung zu {target} fehlgeschlagen: {e}")),
                    );
                    return;
                }
            };

            let _ = stream.set_read_timeout(Some(RESPONSE_TIMEOUT));
            let local_name = lock_unpoison(&state.display_name).clone();
            let req = NetMessage::SessionRequest {
                from_peer_id: state.peer_id,
                from_name: local_name,
                kind,
            };

            if let Err(e) = write_frame(&mut stream, &req) {
                emit_event(
                    &state,
                    NetEvent::Error(format!("Anfrage konnte nicht gesendet werden: {e}")),
                );
                return;
            }

            match read_frame(&mut stream) {
                Ok(NetMessage::SessionResponse {
                    accepted,
                    from_name,
                    kind: resp_kind,
                }) => {
                    let _ = stream.set_read_timeout(None);
                    if !accepted {
                        emit_event(&state, NetEvent::RequestDeclined { by_name: from_name });
                        return;
                    }

                    if start_active_session(&state, stream, from_name.clone(), None).is_err() {
                        return;
                    }

                    let (send_snapshot, clear_local) = match resp_kind {
                        SessionRequestKind::ShareMine => (true, false),
                        SessionRequestKind::NewShared => (false, true),
                        SessionRequestKind::JoinTheirs => (false, true),
                    };

                    emit_event(
                        &state,
                        NetEvent::SessionStarted {
                            peer_name: from_name,
                            send_snapshot,
                            clear_local,
                        },
                    );
                }
                Ok(_) => {
                    emit_event(
                        &state,
                        NetEvent::Error("Unerwartete Antwort auf Sitzungsanfrage".to_string()),
                    );
                }
                Err(e) => {
                    emit_event(
                        &state,
                        NetEvent::Error(format!("Keine Antwort von {target}: {e}")),
                    );
                }
            }
        });
    }

    pub fn respond_to_request(&self, accept: bool, snapshot_if_sending: Option<BoardSnapshot>) {
        let pending = lock_unpoison(&self.state.pending_incoming).take();
        let Some(PendingIncoming {
            mut stream,
            from_name,
            kind,
        }) = pending
        else {
            return;
        };

        let local_name = lock_unpoison(&self.state.display_name).clone();
        if !accept {
            let _ = write_frame(
                &mut stream,
                &NetMessage::SessionResponse {
                    accepted: false,
                    from_name: local_name,
                    kind,
                },
            );
            return;
        }

        if self.is_connected() {
            let _ = write_frame(
                &mut stream,
                &NetMessage::SessionResponse {
                    accepted: false,
                    from_name: local_name,
                    kind,
                },
            );
            return;
        }

        if let Err(e) = write_frame(
            &mut stream,
            &NetMessage::SessionResponse {
                accepted: true,
                from_name: local_name,
                kind,
            },
        ) {
            emit_event(
                &self.state,
                NetEvent::Error(format!("Antwort konnte nicht gesendet werden: {e}")),
            );
            return;
        }

        let has_snapshot = snapshot_if_sending.is_some();
        if start_active_session(&self.state, stream, from_name.clone(), snapshot_if_sending)
            .is_err()
        {
            return;
        }

        let send_snapshot = !has_snapshot && matches!(kind, SessionRequestKind::JoinTheirs);
        let clear_local = matches!(
            kind,
            SessionRequestKind::ShareMine | SessionRequestKind::NewShared
        );

        emit_event(
            &self.state,
            NetEvent::SessionStarted {
                peer_name: from_name,
                send_snapshot,
                clear_local,
            },
        );
    }

    pub fn send_message(&self, msg: NetMessage) {
        let guard = lock_unpoison(&self.state.active_session);
        if let Some(session) = guard.as_ref() {
            let _ = session.tx.send(msg);
        }
    }

    pub fn disconnect(&self) {
        let session = lock_unpoison(&self.state.active_session).take();
        self.state.in_session.store(false, Ordering::Relaxed);
        if let Some(session) = session {
            session.local_disconnect.store(true, Ordering::Relaxed);
            if session.tx.send(NetMessage::Disconnect).is_err() {
                let _ = session.shutdown_stream.shutdown(Shutdown::Both);
            }
        }
    }

    pub fn poll_events(&self) -> Vec<NetEvent> {
        let rx = lock_unpoison(&self.event_rx);
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        events
    }
}

impl Drop for NetManager {
    fn drop(&mut self) {
        self.state.shutdown.store(true, Ordering::Relaxed);
        self.disconnect();
    }
}

fn lock_unpoison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit_event(state: &SharedState, event: NetEvent) {
    let tx = lock_unpoison(&state.event_tx).clone();
    let _ = tx.send(event);
}

fn generate_peer_id() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let pid = u64::from(std::process::id());
    let seq = u64::from(PEER_ID_SEQ.fetch_add(1, Ordering::Relaxed));
    let mut x = nanos ^ pid.rotate_left(17) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let id = (x as u32) ^ ((x >> 32) as u32);
    if id == 0 {
        1
    } else {
        id
    }
}

fn accept_loop(listener: TcpListener, state: Arc<SharedState>) {
    if let Err(e) = listener.set_nonblocking(true) {
        emit_event(
            &state,
            NetEvent::Error(format!("TCP listener nonblocking failed: {e}")),
        );
        return;
    }

    while !state.shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _addr)) => {
                let state_conn = Arc::clone(&state);
                thread::spawn(move || handle_incoming_tcp(stream, state_conn));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                if !state.shutdown.load(Ordering::Relaxed) {
                    emit_event(&state, NetEvent::Error(format!("TCP accept error: {e}")));
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn handle_incoming_tcp(mut stream: TcpStream, state: Arc<SharedState>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));

    let msg = match read_frame(&mut stream) {
        Ok(m) => m,
        Err(_) => return,
    };
    let _ = stream.set_read_timeout(None);

    let NetMessage::SessionRequest {
        from_peer_id: _,
        from_name,
        kind,
    } = msg
    else {
        return;
    };

    let already_busy = lock_unpoison(&state.active_session).is_some()
        || lock_unpoison(&state.pending_incoming).is_some();
    if already_busy {
        let local_name = lock_unpoison(&state.display_name).clone();
        let _ = write_frame(
            &mut stream,
            &NetMessage::SessionResponse {
                accepted: false,
                from_name: local_name,
                kind,
            },
        );
        return;
    }

    {
        let mut guard = lock_unpoison(&state.pending_incoming);
        if guard.is_some() {
            let local_name = lock_unpoison(&state.display_name).clone();
            drop(guard);
            let _ = write_frame(
                &mut stream,
                &NetMessage::SessionResponse {
                    accepted: false,
                    from_name: local_name,
                    kind,
                },
            );
            return;
        }
        *guard = Some(PendingIncoming {
            stream,
            from_name: from_name.clone(),
            kind,
        });
    }

    emit_event(&state, NetEvent::IncomingRequest { from_name, kind });
}

fn start_active_session(
    state: &Arc<SharedState>,
    stream: TcpStream,
    peer_name: String,
    initial_snapshot: Option<BoardSnapshot>,
) -> Result<(), ()> {
    let reader_stream = match stream.try_clone() {
        Ok(s) => s,
        Err(e) => {
            emit_event(
                state,
                NetEvent::Error(format!("TCP stream clone failed: {e}")),
            );
            return Err(());
        }
    };
    let shutdown_stream = match stream.try_clone() {
        Ok(s) => s,
        Err(e) => {
            emit_event(
                state,
                NetEvent::Error(format!("TCP stream clone failed: {e}")),
            );
            return Err(());
        }
    };

    let (tx, rx) = mpsc::channel::<NetMessage>();
    if let Some(snapshot) = initial_snapshot {
        let _ = tx.send(NetMessage::BoardSnapshot(snapshot));
    }

    let session_id = SESSION_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    let local_disconnect = Arc::new(AtomicBool::new(false));

    {
        let mut guard = lock_unpoison(&state.active_session);
        if guard.is_some() {
            let _ = tx.send(NetMessage::Disconnect);
            let _ = shutdown_stream.shutdown(Shutdown::Both);
            return Err(());
        }
        *guard = Some(ActiveSession {
            id: session_id,
            peer_name,
            tx,
            local_disconnect: Arc::clone(&local_disconnect),
            shutdown_stream,
        });
    }
    state.in_session.store(true, Ordering::Relaxed);

    thread::spawn(move || writer_loop(stream, rx));

    let state_reader = Arc::clone(state);
    thread::spawn(move || reader_loop(reader_stream, state_reader, session_id, local_disconnect));

    Ok(())
}

fn writer_loop(mut stream: TcpStream, rx: mpsc::Receiver<NetMessage>) {
    while let Ok(msg) = rx.recv() {
        let is_disconnect = matches!(msg, NetMessage::Disconnect);
        let write_err = write_frame(&mut stream, &msg).is_err();
        if is_disconnect || write_err {
            let _ = stream.shutdown(Shutdown::Both);
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn reader_loop(
    mut stream: TcpStream,
    state: Arc<SharedState>,
    session_id: u64,
    local_disconnect: Arc<AtomicBool>,
) {
    let disconnect_reason: Option<String> = loop {
        match read_frame(&mut stream) {
            Ok(NetMessage::Disconnect) => {
                break Some("Partner hat die Verbindung getrennt".to_string());
            }
            Ok(msg) => {
                emit_event(&state, NetEvent::MessageReceived(msg));
            }
            Err(e) => {
                break Some(e);
            }
        }
    };

    {
        let mut guard = lock_unpoison(&state.active_session);
        if guard.as_ref().is_some_and(|s| s.id == session_id) {
            *guard = None;
            state.in_session.store(false, Ordering::Relaxed);
        }
    }

    let _ = stream.shutdown(Shutdown::Both);

    if !local_disconnect.load(Ordering::Relaxed) && !state.shutdown.load(Ordering::Relaxed) {
        if let Some(reason) = disconnect_reason {
            emit_event(&state, NetEvent::PeerDisconnected { reason });
        }
    }
}

fn discovery_loop(state: Arc<SharedState>) {
    let socket = match UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)) {
        Ok(s) => s,
        Err(_) => match UdpSocket::bind(("0.0.0.0", 0)) {
            Ok(s) => s,
            Err(e) => {
                emit_event(
                    &state,
                    NetEvent::Error(format!("UDP discovery bind failed: {e}")),
                );
                return;
            }
        },
    };

    let _ = socket.set_broadcast(true);
    let _ = socket.set_nonblocking(true);
    let _ = socket.join_multicast_v4(&MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED);

    let broadcast_target = SocketAddr::from((Ipv4Addr::BROADCAST, DISCOVERY_PORT));
    let multicast_target = SocketAddr::from((MULTICAST_ADDR, DISCOVERY_PORT));
    let mut recv_buf = [0_u8; 4096];
    let mut last_beacon = Instant::now() - BEACON_INTERVAL;

    while !state.shutdown.load(Ordering::Relaxed) {
        if last_beacon.elapsed() >= BEACON_INTERVAL {
            last_beacon = Instant::now();
            let name = lock_unpoison(&state.display_name).clone();
            let beacon = DiscoveryBeacon {
                magic: BEACON_MAGIC.to_string(),
                peer_id: state.peer_id,
                name,
                tcp_port: state.tcp_port,
                in_session: state.in_session.load(Ordering::Relaxed),
            };
            if let Ok(bytes) = serde_json::to_vec(&beacon) {
                let _ = socket.send_to(&bytes, broadcast_target);
                let _ = socket.send_to(&bytes, multicast_target);
            }

            let mut guard = lock_unpoison(&state.peers);
            guard.retain(|_, (_, seen)| seen.elapsed() <= PEER_TTL);
        }

        loop {
            match socket.recv_from(&mut recv_buf) {
                Ok((len, src_addr)) => {
                    if let Ok(beacon) = serde_json::from_slice::<DiscoveryBeacon>(&recv_buf[..len])
                    {
                        if beacon.magic == BEACON_MAGIC
                            && beacon.peer_id != 0
                            && beacon.peer_id != state.peer_id
                            && beacon.tcp_port != 0
                        {
                            let peer = DiscoveredPeer {
                                peer_id: beacon.peer_id,
                                name: beacon.name,
                                tcp_addr: SocketAddr::new(src_addr.ip(), beacon.tcp_port),
                                in_session: beacon.in_session,
                            };
                            let mut guard = lock_unpoison(&state.peers);
                            guard.insert(beacon.peer_id, (peer, Instant::now()));
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io::Cursor;

    fn poll_until<F>(mgr: &NetManager, buf: &mut VecDeque<NetEvent>, mut predicate: F) -> NetEvent
    where
        F: FnMut(&NetEvent) -> bool,
    {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            for ev in mgr.poll_events() {
                buf.push_back(ev);
            }
            if let Some(pos) = buf.iter().position(&mut predicate) {
                if let Some(ev) = buf.remove(pos) {
                    return ev;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("Timed out waiting for NetEvent");
    }

    #[test]
    fn test_frame_roundtrip_snapshot_and_stroke() {
        let mut canvas = CanvasState::new();
        canvas.set_peer_id_prefix(0x42);

        canvas.begin_stroke_colored(4.5, StrokeColor::BLUE, WorldPoint::new(10.0, 20.0), 0.4);
        canvas.append_point(WorldPoint::new(35.0, 60.0), 0.85);
        let stroke = canvas.end_stroke_returning().unwrap();

        let asset_id = canvas.add_media_asset("image/png".to_string(), vec![137, 80, 78, 71]);
        canvas.add_media_items_with_undo(vec![(
            asset_id,
            MediaKind::PdfPage { page_index: 2 },
            100.0,
            200.0,
            595.0,
            842.0,
        )]);

        let snapshot = BoardSnapshot::from_canvas(&canvas);
        let snap_msg = NetMessage::BoardSnapshot(snapshot.clone());
        let stroke_msg = NetMessage::StrokeAdded(NetStroke::from(&stroke));

        let mut buf = Vec::new();
        write_frame(&mut buf, &snap_msg).unwrap();
        write_frame(&mut buf, &stroke_msg).unwrap();

        let mut cursor = Cursor::new(buf);
        let decoded_snap = read_frame(&mut cursor).unwrap();
        let decoded_stroke = read_frame(&mut cursor).unwrap();

        assert_eq!(decoded_snap, snap_msg);
        assert_eq!(decoded_stroke, stroke_msg);

        let restored = snapshot.into_canvas(Camera::default());
        assert_eq!(restored.stroke_count(), 1);
        assert_eq!(restored.media_assets().len(), 1);
        assert_eq!(restored.media_items().len(), 1);
        assert_eq!(
            restored.media_items()[0].kind,
            MediaKind::PdfPage { page_index: 2 }
        );
        let restored_stroke = restored.stroke_by_id(stroke.id).unwrap();
        assert_eq!(restored_stroke.color, StrokeColor::BLUE);
        assert_eq!(restored_stroke.points.len(), 2);
        assert!(restored_stroke.bounds.is_some());
    }

    #[test]
    fn test_loopback_session_share_and_live_sync() {
        let alice = NetManager::new_with_discovery("Alice".to_string(), false);
        let bob = NetManager::new_with_discovery("Bob".to_string(), false);
        let mut alice_q = VecDeque::new();
        let mut bob_q = VecDeque::new();

        assert_ne!(alice.local_peer_id(), 0);
        assert_ne!(bob.local_peer_id(), 0);
        assert_ne!(alice.local_peer_id(), bob.local_peer_id());
        assert!(!alice.local_addr_display().is_empty());

        let mut bob_canvas = CanvasState::new();
        bob_canvas.set_peer_id_prefix(bob.local_peer_id());
        bob_canvas.begin_stroke_colored(3.0, StrokeColor::RED, WorldPoint::new(0.0, 0.0), 0.5);
        bob_canvas.append_point(WorldPoint::new(25.0, 25.0), 0.9);
        bob_canvas.end_stroke();
        let snapshot = BoardSnapshot::from_canvas(&bob_canvas);

        let bob_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, bob.local_tcp_port()));
        alice.send_request(bob_addr, SessionRequestKind::JoinTheirs);

        let req_ev = poll_until(&bob, &mut bob_q, |ev| {
            matches!(ev, NetEvent::IncomingRequest { .. })
        });
        assert_eq!(
            req_ev,
            NetEvent::IncomingRequest {
                from_name: "Alice".to_string(),
                kind: SessionRequestKind::JoinTheirs,
            }
        );

        bob.respond_to_request(true, Some(snapshot));

        let bob_started = poll_until(&bob, &mut bob_q, |ev| {
            matches!(ev, NetEvent::SessionStarted { .. })
        });
        assert_eq!(
            bob_started,
            NetEvent::SessionStarted {
                peer_name: "Alice".to_string(),
                send_snapshot: false,
                clear_local: false,
            }
        );

        let alice_started = poll_until(&alice, &mut alice_q, |ev| {
            matches!(ev, NetEvent::SessionStarted { .. })
        });
        assert_eq!(
            alice_started,
            NetEvent::SessionStarted {
                peer_name: "Bob".to_string(),
                send_snapshot: false,
                clear_local: true,
            }
        );

        assert!(alice.is_connected());
        assert!(bob.is_connected());
        assert_eq!(alice.connected_peer_name().as_deref(), Some("Bob"));
        assert_eq!(bob.connected_peer_name().as_deref(), Some("Alice"));

        // Alice receives Bob's initial BoardSnapshot
        let snap_ev = poll_until(&alice, &mut alice_q, |ev| {
            matches!(ev, NetEvent::MessageReceived(NetMessage::BoardSnapshot(_)))
        });
        let NetEvent::MessageReceived(NetMessage::BoardSnapshot(snap)) = snap_ev else {
            unreachable!();
        };
        let mut alice_canvas = snap.into_canvas(Camera::default());
        alice_canvas.set_peer_id_prefix(alice.local_peer_id());
        assert_eq!(alice_canvas.stroke_count(), 1);

        // Alice draws a new stroke and sends it live to Bob
        alice_canvas.begin_stroke_colored(5.0, StrokeColor::GREEN, WorldPoint::new(10.0, 0.0), 0.7);
        alice_canvas.append_point(WorldPoint::new(50.0, 50.0), 0.7);
        let live_stroke = alice_canvas.end_stroke_returning().unwrap();
        alice.send_message(NetMessage::StrokeAdded(NetStroke::from(&live_stroke)));

        let stroke_ev = poll_until(&bob, &mut bob_q, |ev| {
            matches!(ev, NetEvent::MessageReceived(NetMessage::StrokeAdded(_)))
        });
        let NetEvent::MessageReceived(NetMessage::StrokeAdded(net_stroke)) = stroke_ev else {
            unreachable!();
        };
        bob_canvas.apply_remote_stroke(net_stroke.into_core());
        assert_eq!(bob_canvas.stroke_count(), 2);
        assert!(bob_canvas.stroke_by_id(live_stroke.id).is_some());

        // Alice disconnects -> Bob receives PeerDisconnected
        alice.disconnect();
        assert!(!alice.is_connected());

        let disc_ev = poll_until(&bob, &mut bob_q, |ev| {
            matches!(ev, NetEvent::PeerDisconnected { .. })
        });
        assert!(matches!(disc_ev, NetEvent::PeerDisconnected { .. }));
        assert!(!bob.is_connected());
    }
}
