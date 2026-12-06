//! Our own sends: opening streams, HEADERS, DATA, RST_STREAM, window grants and
//! SETTINGS, kept in step with the state the peer's frames drive.

use super::{Class, Connection, Role, S, Stream};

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

impl Connection {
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
        if id == 0 {
            return Err(SendError::BadState);
        }
        match self.class(id) {
            Class::Idle => Err(SendError::BadState),
            Class::Closed => Err(SendError::NoStream),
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
