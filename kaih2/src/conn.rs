//! The connection: stream states (RFC 9113 5.1), identifiers (5.1.1),
//! concurrency (5.1.2), flow-control windows (5.2, 6.9), SETTINGS
//! synchronisation (6.5.3) and the assembly of field blocks (6.2, 6.10), as a
//! state machine fed by parsed [`Frame`]s and by the caller's own sends. It
//! moves no bytes: it says what the peer's frame did ([`Event`]) or which
//! error it is ([`Failure`]), and the caller writes the answers with the
//! `write_*` functions of [`crate::frame`].

use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;

use crate::Code;
use crate::fail::{Failure, conn};
use crate::flow::{Window, overflow};
use crate::frame::Frame;
use crate::settings::{self, Settings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Client,
    Server,
}

/// A stream's state (5.1). `Idle` and `Closed` are not stored: an identifier
/// above the highest the initiator has used is idle, a lower one that is not
/// stored is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    ReservedRemote,
    Open,
    HalfClosedLocal,
    HalfClosedRemote,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// What we tell the peer, applied when it acknowledges. Its
    /// `max_concurrent_streams` bounds the streams the peer may open.
    pub local: Settings,
    /// The most octets of one field block (HEADERS or PUSH_PROMISE and its
    /// CONTINUATIONs) held before it is decoded; past it, ENHANCE_YOUR_CALM.
    pub max_header_block: usize,
    /// The most frames of one field block, empty ones too.
    pub max_header_frames: usize,
    /// The most streams of either kind in the table, whatever the settings say.
    pub max_streams: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            local: Settings {
                max_concurrent_streams: Some(100),
                ..Settings::default()
            },
            max_header_block: 64 * 1024,
            max_header_frames: 32,
            max_streams: 1000,
        }
    }
}

/// What to do with a field block that has arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handling {
    /// Decode it and use it.
    Deliver,
    /// Decode it to keep the compression state, then drop it: the stream was
    /// reset by us and the frame was already in flight (5.1, "closed").
    Discard,
    /// Decode it, drop it and send RST_STREAM with REFUSED_STREAM for the
    /// stream (the new stream or the promise is over a limit).
    Refuse,
}

/// What a frame did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// DATA took `len` octets of the windows (padding counts). Give them back
    /// with [`Connection::grant`] once the application has used them.
    Data {
        stream: u32,
        len: u32,
        end_stream: bool,
        /// The stream was reset by us; drop the data.
        discard: bool,
    },
    /// Part of a field block was held; more frames follow.
    Continued,
    /// A whole field block is in [`Connection::block`]: hand it to the HPACK
    /// decoder, in the order they arrive.
    Block {
        stream: u32,
        end_stream: bool,
        /// For a PUSH_PROMISE, the stream it promises.
        promised: Option<u32>,
        how: Handling,
    },
    Priority {
        stream: u32,
    },
    /// The peer reset the stream.
    Reset {
        stream: u32,
        code: Code,
    },
    /// The peer's settings, now in [`Connection::peer`]: acknowledge them with
    /// `write_settings_ack` and tell the HPACK encoder
    /// `header_table_size`.
    Settings,
    /// The peer applied our oldest unacknowledged settings, which are now in
    /// [`Connection::local`]: tell the HPACK decoder `header_table_size`.
    SettingsAck(Settings),
    /// Answer with `write_ping(data, true)`.
    Ping {
        data: [u8; 8],
    },
    PingAck {
        data: [u8; 8],
    },
    GoAway {
        last_stream: u32,
        code: Code,
    },
    WindowUpdate {
        stream: u32,
        increment: u32,
    },
    /// A frame of an unknown type, or a WINDOW_UPDATE, PRIORITY or RST_STREAM
    /// for a stream that is gone.
    Ignored,
}

/// Why one of our own sends was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// Only a client opens streams here (server push is not sent).
    NotClient,
    /// The peer's concurrent stream limit, or ours, is full.
    StreamLimit,
    /// No identifiers left (5.1.1).
    IdsExhausted,
    /// The peer sent GOAWAY.
    GoAway,
    /// The stream is idle or closed.
    NoStream,
    /// The frame is not allowed in the stream's state.
    BadState,
    /// More than the connection or stream window holds.
    Window,
    /// More than the peer's SETTINGS_MAX_FRAME_SIZE.
    FrameTooLarge,
    /// Too many SETTINGS frames wait for an acknowledgement.
    TooManySettings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum S {
    ReservedRemote,
    Open,
    HalfLocal,
    HalfRemote,
}

struct Stream {
    state: S,
    send: Window,
    recv: Window,
}

struct Cont {
    stream: u32,
    end_stream: bool,
    promised: Option<u32>,
    how: Handling,
    frames: usize,
}

const RESETS: usize = 64;
const PENDING_SETTINGS: usize = 16;

pub struct Connection {
    role: Role,
    cfg: Config,
    local: Settings,
    peer: Settings,
    pending: VecDeque<Settings>,
    got_settings: bool,
    streams: BTreeMap<u32, Stream>,
    last_local: u32,
    last_peer: u32,
    open_local: u32,
    open_peer: u32,
    reserved: u32,
    conn_send: Window,
    conn_recv: Window,
    block: Vec<u8>,
    cont: Option<Cont>,
    resets: VecDeque<u32>,
    goaway: Option<(u32, Code)>,
    work: u64,
}

enum Class {
    Idle,
    Closed,
    Active,
}

impl Connection {
    pub fn new(role: Role, cfg: Config) -> Self {
        Connection {
            role,
            local: Settings::default(),
            peer: Settings::default(),
            pending: VecDeque::new(),
            got_settings: false,
            streams: BTreeMap::new(),
            last_local: 0,
            last_peer: 0,
            open_local: 0,
            open_peer: 0,
            reserved: 0,
            conn_send: Window::new(65_535),
            conn_recv: Window::new(65_535),
            block: Vec::new(),
            cont: None,
            resets: VecDeque::new(),
            goaway: None,
            work: 0,
            cfg,
        }
    }

    /// The settings to send first (the connection preface's SETTINGS, 3.4):
    /// the entries of `cfg.local`, which apply once the peer acknowledges.
    pub fn initial_settings(&mut self) -> Vec<(u16, u32)> {
        self.pending.push_back(self.cfg.local);
        self.cfg.local.entries()
    }

    /// Queue new settings of ours: returns the entries to write, and they
    /// apply when the oldest unacknowledged SETTINGS is acknowledged.
    pub fn send_settings(&mut self, s: Settings) -> Result<Vec<(u16, u32)>, SendError> {
        if self.pending.len() >= PENDING_SETTINGS {
            return Err(SendError::TooManySettings);
        }
        self.pending.push_back(s);
        Ok(s.entries())
    }

    pub fn role(&self) -> Role {
        self.role
    }

    /// Our settings as the peer has acknowledged them.
    pub fn local(&self) -> &Settings {
        &self.local
    }

    /// The peer's settings as received.
    pub fn peer(&self) -> &Settings {
        &self.peer
    }

    /// The largest payload to accept now: [`frame::decode`](crate::frame::decode)'s
    /// `max_len`.
    pub fn max_recv_frame(&self) -> u32 {
        self.local.max_frame_size
    }

    /// The whole field block of the last [`Event::Block`].
    pub fn block(&self) -> &[u8] {
        &self.block
    }

    pub fn goaway_received(&self) -> Option<(u32, Code)> {
        self.goaway
    }

    /// Streams in the table: open, half-closed and reserved.
    pub fn streams(&self) -> usize {
        self.streams.len()
    }

    /// Steps taken: one per frame, one per stream a SETTINGS change visits,
    /// one per SETTINGS entry.
    pub fn work(&self) -> u64 {
        self.work
    }

    fn is_local(&self, id: u32) -> bool {
        (id % 2 == 1) == (self.role == Role::Client)
    }

    fn class(&self, id: u32) -> Class {
        let highest = if self.is_local(id) {
            self.last_local
        } else {
            self.last_peer
        };
        if id > highest {
            Class::Idle
        } else if self.streams.contains_key(&id) {
            Class::Active
        } else {
            Class::Closed
        }
    }

    pub fn state(&self, id: u32) -> State {
        match self.class(id) {
            Class::Idle => State::Idle,
            Class::Closed => State::Closed,
            Class::Active => match self.streams[&id].state {
                S::ReservedRemote => State::ReservedRemote,
                S::Open => State::Open,
                S::HalfLocal => State::HalfClosedLocal,
                S::HalfRemote => State::HalfClosedRemote,
            },
        }
    }

    /// The octets we may send on a stream (id 0: the connection), if it can
    /// carry DATA.
    pub fn send_window(&self, id: u32) -> Option<u32> {
        if id == 0 {
            return Some(self.conn_send.available());
        }
        match self.streams.get(&id)?.state {
            S::Open | S::HalfRemote => Some(self.streams[&id].send.available()),
            _ => None,
        }
    }

    /// The octets the peer may send on a stream (id 0: the connection).
    pub fn recv_window(&self, id: u32) -> Option<u32> {
        if id == 0 {
            return Some(self.conn_recv.available());
        }
        self.streams.get(&id).map(|s| s.recv.available())
    }

    fn was_reset(&self, id: u32) -> bool {
        self.resets.contains(&id)
    }

    fn remember_reset(&mut self, id: u32) {
        if self.resets.len() == RESETS {
            self.resets.pop_front();
        }
        self.resets.push_back(id);
    }

    /// Take a stream out of the table, keeping the counts.
    fn finish(&mut self, id: u32) {
        if let Some(s) = self.streams.remove(&id) {
            match (s.state, self.is_local(id)) {
                (S::ReservedRemote, _) => self.reserved -= 1,
                (_, true) => self.open_local -= 1,
                (_, false) => self.open_peer -= 1,
            }
        }
    }

    fn cap_peer(&self) -> u32 {
        self.local
            .max_concurrent_streams
            .unwrap_or(u32::MAX)
            .min(self.cfg.max_streams)
    }

    fn new_stream(&self, state: S) -> Stream {
        Stream {
            state,
            send: Window::new(self.peer.initial_window_size),
            recv: Window::new(self.local.initial_window_size),
        }
    }

    // ---- receiving ----

    /// Apply one frame from the peer.
    pub fn recv(&mut self, f: &Frame<'_>) -> Result<Event, Failure> {
        self.work += 1;
        // 3.4: the first frame is a SETTINGS.
        if !self.got_settings && !matches!(f, Frame::Settings { ack: false, .. }) {
            return conn(Code::ProtocolError);
        }
        // 6.2, 6.10: a field block is contiguous.
        match (&self.cont, f) {
            (Some(c), Frame::Continuation { stream, .. }) if c.stream == *stream => {}
            (Some(_), _) | (None, Frame::Continuation { .. }) => {
                return conn(Code::ProtocolError);
            }
            _ => {}
        }
        let r = self.dispatch(f);
        if let Err(Failure::Stream(id, _)) = r {
            self.reset_stream(id);
        }
        r
    }

    fn reset_stream(&mut self, id: u32) {
        if !matches!(self.class(id), Class::Idle) {
            self.finish(id);
            self.remember_reset(id);
        }
    }

    fn dispatch(&mut self, f: &Frame<'_>) -> Result<Event, Failure> {
        match *f {
            Frame::Data {
                stream,
                end_stream,
                flow_len,
                ..
            } => self.on_data(stream, end_stream, flow_len),
            Frame::Headers {
                stream,
                end_stream,
                end_headers,
                fragment,
                ..
            } => self.on_headers(stream, end_stream, end_headers, fragment),
            Frame::Continuation {
                end_headers,
                fragment,
                ..
            } => self.on_continuation(end_headers, fragment),
            Frame::PushPromise {
                stream,
                promised,
                end_headers,
                fragment,
            } => self.on_push(stream, promised, end_headers, fragment),
            Frame::Priority { stream, .. } => Ok(Event::Priority { stream }),
            Frame::RstStream { stream, code } => match self.class(stream) {
                Class::Idle => conn(Code::ProtocolError),
                Class::Closed => Ok(Event::Ignored),
                Class::Active => {
                    self.finish(stream);
                    Ok(Event::Reset { stream, code })
                }
            },
            Frame::Settings {
                ack: false,
                entries,
            } => self.on_settings(entries),
            Frame::Settings { ack: true, .. } => self.on_settings_ack(),
            Frame::Ping { ack, data } => Ok(if ack {
                Event::PingAck { data }
            } else {
                Event::Ping { data }
            }),
            Frame::GoAway {
                last_stream, code, ..
            } => {
                self.goaway = Some((last_stream, code));
                Ok(Event::GoAway { last_stream, code })
            }
            Frame::WindowUpdate { stream, increment } => self.on_window(stream, increment),
            Frame::Unknown { .. } => Ok(Event::Ignored),
            Frame::Invalid { stream, code } => Err(Failure::Stream(stream, code)),
        }
    }

    fn on_data(&mut self, id: u32, end_stream: bool, len: u32) -> Result<Event, Failure> {
        // DATA counts against the connection window whatever becomes of it
        // (5.1, "closed").
        if !self.conn_recv.consume(len) {
            return overflow();
        }
        let ev = |discard| Event::Data {
            stream: id,
            len,
            end_stream,
            discard,
        };
        match self.class(id) {
            Class::Idle => conn(Code::ProtocolError),
            Class::Closed if self.was_reset(id) => Ok(ev(true)),
            Class::Closed => conn(Code::StreamClosed),
            Class::Active => {
                let s = self.streams.get_mut(&id).unwrap();
                match s.state {
                    S::ReservedRemote => conn(Code::ProtocolError),
                    S::HalfRemote => Err(Failure::Stream(id, Code::StreamClosed)),
                    S::Open | S::HalfLocal => {
                        if !s.recv.consume(len) {
                            return Err(Failure::Stream(id, Code::FlowControlError));
                        }
                        if end_stream {
                            self.peer_ended(id);
                        }
                        Ok(ev(false))
                    }
                }
            }
        }
    }

    /// The peer sent END_STREAM on `id`.
    fn peer_ended(&mut self, id: u32) {
        match self.streams.get_mut(&id).map(|s| s.state) {
            Some(S::Open) => self.streams.get_mut(&id).unwrap().state = S::HalfRemote,
            Some(S::HalfLocal) => self.finish(id),
            _ => {}
        }
    }

    fn begin_block(
        &mut self,
        c: Cont,
        end_headers: bool,
        fragment: &[u8],
    ) -> Result<Event, Failure> {
        self.block.clear();
        // The cap comes before the HPACK decoder ever sees the block.
        if fragment.len() > self.cfg.max_header_block {
            return conn(Code::EnhanceYourCalm);
        }
        self.block.extend_from_slice(fragment);
        self.finish_block(c, end_headers)
    }

    fn finish_block(&mut self, c: Cont, end_headers: bool) -> Result<Event, Failure> {
        if !end_headers {
            self.cont = Some(c);
            return Ok(Event::Continued);
        }
        self.cont = None;
        Ok(Event::Block {
            stream: c.stream,
            end_stream: c.end_stream,
            promised: c.promised,
            how: c.how,
        })
    }

    fn on_headers(
        &mut self,
        id: u32,
        end_stream: bool,
        end_headers: bool,
        fragment: &[u8],
    ) -> Result<Event, Failure> {
        let mut how = Handling::Deliver;
        match self.class(id) {
            Class::Idle => {
                // A new stream: the peer's parity, and above all it has used
                // (5.1.1). Our own idle identifiers are not the peer's to use.
                if self.is_local(id) || self.role == Role::Client {
                    return conn(Code::ProtocolError);
                }
                self.last_peer = id;
                if self.open_peer >= self.cap_peer() {
                    how = Handling::Refuse;
                    self.remember_reset(id);
                } else {
                    let s = self.new_stream(S::Open);
                    self.streams.insert(id, s);
                    self.open_peer += 1;
                    if end_stream {
                        self.peer_ended(id);
                    }
                }
            }
            Class::Closed if self.was_reset(id) => how = Handling::Discard,
            Class::Closed => return conn(Code::StreamClosed),
            Class::Active => {
                let s = self.streams.get_mut(&id).unwrap();
                match s.state {
                    S::Open | S::HalfLocal => {
                        if end_stream {
                            self.peer_ended(id);
                        }
                    }
                    S::ReservedRemote => {
                        // The pushed response: we have nothing to send.
                        s.state = S::HalfLocal;
                        self.reserved -= 1;
                        self.open_peer += 1;
                        if end_stream {
                            self.finish(id);
                        }
                    }
                    // A field block must still be decoded, so this is the
                    // connection's error, not just the stream's.
                    S::HalfRemote => return conn(Code::StreamClosed),
                }
            }
        }
        let c = Cont {
            stream: id,
            end_stream,
            promised: None,
            how,
            frames: 1,
        };
        self.begin_block(c, end_headers, fragment)
    }

    fn on_push(
        &mut self,
        id: u32,
        promised: u32,
        end_headers: bool,
        fragment: &[u8],
    ) -> Result<Event, Failure> {
        if self.role == Role::Server || !self.local.enable_push {
            return conn(Code::ProtocolError);
        }
        // The promised stream is the server's: even, and above every one it
        // has used.
        if self.is_local(promised) || promised <= self.last_peer {
            return conn(Code::ProtocolError);
        }
        let mut how = Handling::Deliver;
        match self.class(id) {
            Class::Idle => return conn(Code::ProtocolError),
            Class::Closed if self.was_reset(id) => how = Handling::Refuse,
            Class::Closed => return conn(Code::StreamClosed),
            Class::Active => match self.streams[&id].state {
                S::Open | S::HalfLocal => {}
                S::HalfRemote => return conn(Code::StreamClosed),
                S::ReservedRemote => return conn(Code::ProtocolError),
            },
        }
        self.last_peer = promised;
        if how == Handling::Deliver && self.open_peer + self.reserved >= self.cap_peer() {
            how = Handling::Refuse;
        }
        if how == Handling::Deliver {
            let s = self.new_stream(S::ReservedRemote);
            self.streams.insert(promised, s);
            self.reserved += 1;
        } else {
            self.remember_reset(promised);
        }
        let c = Cont {
            stream: id,
            end_stream: false,
            promised: Some(promised),
            how,
            frames: 1,
        };
        self.begin_block(c, end_headers, fragment)
    }

    fn on_continuation(&mut self, end_headers: bool, fragment: &[u8]) -> Result<Event, Failure> {
        let mut c = self.cont.take().unwrap();
        c.frames += 1;
        if c.frames > self.cfg.max_header_frames
            || fragment.len()
                > self.cfg.max_header_block - self.block.len().min(self.cfg.max_header_block)
        {
            return conn(Code::EnhanceYourCalm);
        }
        self.block.extend_from_slice(fragment);
        self.finish_block(c, end_headers)
    }

    fn on_settings(&mut self, entries: crate::frame::Entries<'_>) -> Result<Event, Failure> {
        let old = self.peer;
        let mut new = old;
        for (id, v) in entries.iter() {
            self.work += 1;
            // 6.5.2: a server must not set ENABLE_PUSH to 1.
            if self.role == Role::Client && id == settings::ENABLE_PUSH && v == 1 {
                return conn(Code::ProtocolError);
            }
            new.apply(id, v)?;
        }
        // 6.9.2: every stream window moves by the difference.
        let delta = new.initial_window_size as i64 - old.initial_window_size as i64;
        if delta != 0 {
            for s in self.streams.values_mut() {
                self.work += 1;
                if !s.send.shift(delta) {
                    return overflow();
                }
            }
        }
        self.peer = new;
        self.got_settings = true;
        Ok(Event::Settings)
    }

    fn on_settings_ack(&mut self) -> Result<Event, Failure> {
        let Some(new) = self.pending.pop_front() else {
            return conn(Code::ProtocolError);
        };
        let delta = new.initial_window_size as i64 - self.local.initial_window_size as i64;
        if delta != 0 {
            for s in self.streams.values_mut() {
                self.work += 1;
                if !s.recv.shift(delta) {
                    return overflow();
                }
            }
        }
        self.local = new;
        Ok(Event::SettingsAck(new))
    }

    fn on_window(&mut self, id: u32, n: u32) -> Result<Event, Failure> {
        let ev = Event::WindowUpdate {
            stream: id,
            increment: n,
        };
        if id == 0 {
            return if self.conn_send.grow(n) {
                Ok(ev)
            } else {
                overflow()
            };
        }
        match self.class(id) {
            Class::Idle => conn(Code::ProtocolError),
            Class::Closed => Ok(Event::Ignored),
            Class::Active => {
                let s = self.streams.get_mut(&id).unwrap();
                if s.state == S::ReservedRemote {
                    return conn(Code::ProtocolError);
                }
                if s.send.grow(n) {
                    Ok(ev)
                } else {
                    Err(Failure::Stream(id, Code::FlowControlError))
                }
            }
        }
    }

    // ---- sending ----

    /// Open a stream with HEADERS (client). Returns its identifier; write the
    /// frame with it.
    pub fn open(&mut self, end_stream: bool) -> Result<u32, SendError> {
        if self.role != Role::Client {
            return Err(SendError::NotClient);
        }
        if self.goaway.is_some() {
            return Err(SendError::GoAway);
        }
        let id = if self.last_local == 0 {
            1
        } else {
            self.last_local + 2
        };
        if id > (1 << 31) - 1 {
            return Err(SendError::IdsExhausted);
        }
        let cap = self
            .peer
            .max_concurrent_streams
            .unwrap_or(u32::MAX)
            .min(self.cfg.max_streams);
        if self.open_local >= cap || self.streams.len() as u32 >= self.cfg.max_streams {
            return Err(SendError::StreamLimit);
        }
        let s = self.new_stream(S::Open);
        self.streams.insert(id, s);
        self.last_local = id;
        self.open_local += 1;
        if end_stream {
            self.local_ended(id);
        }
        Ok(id)
    }

    /// We sent END_STREAM on `id`.
    fn local_ended(&mut self, id: u32) {
        match self.streams.get_mut(&id).map(|s| s.state) {
            Some(S::Open) => self.streams.get_mut(&id).unwrap().state = S::HalfLocal,
            Some(S::HalfRemote) => self.finish(id),
            _ => {}
        }
    }

    fn sendable(&self, id: u32) -> Result<&Stream, SendError> {
        match self.class(id) {
            Class::Idle | Class::Closed => Err(SendError::NoStream),
            Class::Active => {
                let s = &self.streams[&id];
                match s.state {
                    S::Open | S::HalfRemote => Ok(s),
                    _ => Err(SendError::BadState),
                }
            }
        }
    }

    /// Send HEADERS on a stream we may send on (a response, trailers).
    pub fn send_headers(&mut self, id: u32, end_stream: bool) -> Result<(), SendError> {
        self.sendable(id)?;
        if end_stream {
            self.local_ended(id);
        }
        Ok(())
    }

    /// Send `len` octets of DATA, padding included. They must fit both
    /// windows and the peer's frame size.
    pub fn send_data(&mut self, id: u32, len: u32, end_stream: bool) -> Result<(), SendError> {
        let s = self.sendable(id)?;
        if len > self.peer.max_frame_size {
            return Err(SendError::FrameTooLarge);
        }
        if len > s.send.available() || len > self.conn_send.available() {
            return Err(SendError::Window);
        }
        self.conn_send.consume(len);
        self.streams.get_mut(&id).unwrap().send.consume(len);
        if end_stream {
            self.local_ended(id);
        }
        Ok(())
    }

    /// Reset a stream (RST_STREAM): it is closed at once, and frames of it
    /// already in flight are dropped quietly.
    pub fn send_rst(&mut self, id: u32) -> Result<(), SendError> {
        match self.class(id) {
            Class::Idle => Err(SendError::BadState),
            Class::Closed => Ok(()),
            Class::Active => {
                self.finish(id);
                self.remember_reset(id);
                Ok(())
            }
        }
    }

    /// Let the peer send `n` more octets on a stream (id 0: the connection),
    /// once the application has used what it was given: write the
    /// WINDOW_UPDATE with the same values.
    pub fn grant(&mut self, id: u32, n: u32) -> Result<(), SendError> {
        if n == 0 {
            return Err(SendError::BadState);
        }
        let ok = if id == 0 {
            self.conn_recv.grow(n)
        } else {
            match self.streams.get_mut(&id) {
                Some(s) if matches!(s.state, S::Open | S::HalfLocal) => s.recv.grow(n),
                _ => return Err(SendError::NoStream),
            }
        };
        if ok { Ok(()) } else { Err(SendError::Window) }
    }
}
