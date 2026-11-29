//! Frame transport and the request/response loop.
//! Ported from ForgeFX v0.9.0-beta: transport/midi.ts (port match, SysEx-only RX)
//! and transport/requestQueue.ts (match / quiet gap / hard timeout).

use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};

/// RX queue depth. The unit broadcasts state while the driver is idle; a bounded
/// queue caps that backlog, and `try_send` keeps midir's callback from ever blocking
/// (frames are dropped once it is full; the next request's stale drain empties it).
const RX_QUEUE: usize = 1024;
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("no Fractal MIDI port found (inputs: {inputs:?}, outputs: {outputs:?})")]
    NoPort {
        inputs: Vec<String>,
        outputs: Vec<String>,
    },
    #[error("midi: {0}")]
    Midi(String),
    #[error("link closed")]
    Closed,
}

/// One SysEx frame per call each way.
pub trait Link: Send {
    fn send(&mut self, frame: &[u8]) -> Result<(), LinkError>;
    /// Next whole frame, or `None` after `timeout` with nothing received.
    fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Tx,
    Rx,
}

pub struct Request<'a> {
    pub frame: &'a [u8],
    /// Hard cap on the whole exchange.
    pub timeout: Duration,
    /// Give up this long after the last received frame (none: wait for `done` or `timeout`).
    pub quiet: Option<Duration>,
    /// True once the collected frames hold the whole answer.
    pub done: &'a dyn Fn(&[Vec<u8>]) -> bool,
}

/// Send `r.frame` and collect frames until `done`, the quiet gap or the timeout.
/// Never fails on silence: the caller judges what arrived (possibly nothing).
/// Frames already waiting before the send are stale (a late tail of an earlier
/// reply); they are dropped so they cannot answer this request.
// ponytail: every frame re-arms the quiet gap (upstream arms it only on frames the
// request "owns"); add an `owns` predicate if unsolicited traffic cuts dumps short.
pub fn request(
    link: &mut dyn Link,
    r: Request,
    tap: &mut dyn FnMut(Dir, &[u8]),
) -> Result<Vec<Vec<u8>>, LinkError> {
    while let Some(stale) = link.recv(Duration::ZERO)? {
        tap(Dir::Rx, &stale);
    }
    tap(Dir::Tx, r.frame);
    link.send(r.frame)?;
    let deadline = Instant::now() + r.timeout;
    let mut frames = Vec::new();
    let mut last_rx: Option<Instant> = None;
    loop {
        let until = match (r.quiet, last_rx) {
            (Some(q), Some(t)) => deadline.min(t + q),
            _ => deadline,
        };
        let now = Instant::now();
        if now >= until {
            return Ok(frames);
        }
        if let Some(f) = link.recv(until - now)? {
            tap(Dir::Rx, &f);
            frames.push(f);
            if (r.done)(&frames) {
                return Ok(frames);
            }
            last_rx = Some(Instant::now());
        }
    }
}

/// transport/midi.ts `FRACTAL_RE`, narrowed to the Axe-Fx: `/fractal|axe[ -]?fx/i`.
fn is_fractal(name: &str) -> bool {
    let n = name.to_lowercase();
    ["fractal", "axefx", "axe-fx", "axe fx"]
        .iter()
        .any(|k| n.contains(k))
}

pub struct MidirLink {
    out: MidiOutputConnection,
    _in: MidiInputConnection<()>,
    rx: Receiver<Vec<u8>>,
}

fn midi_err(e: impl std::fmt::Display) -> LinkError {
    LinkError::Midi(e.to_string())
}

impl MidirLink {
    /// Open the first Fractal-named input and output. Returns the input port's name.
    pub fn open_auto() -> Result<(MidirLink, String), LinkError> {
        let mut input = MidiInput::new("axecontrol-in").map_err(midi_err)?;
        input.ignore(Ignore::None); // receive SysEx (ignored by default)
        let output = MidiOutput::new("axecontrol-out").map_err(midi_err)?;
        let in_ports: Vec<_> = input
            .ports()
            .into_iter()
            .map(|p| (input.port_name(&p).unwrap_or_default(), p))
            .collect();
        let out_ports: Vec<_> = output
            .ports()
            .into_iter()
            .map(|p| (output.port_name(&p).unwrap_or_default(), p))
            .collect();
        let ii = in_ports.iter().position(|(n, _)| is_fractal(n));
        let oi = out_ports.iter().position(|(n, _)| is_fractal(n));
        let (Some(ii), Some(oi)) = (ii, oi) else {
            return Err(LinkError::NoPort {
                inputs: in_ports.into_iter().map(|(n, _)| n).collect(),
                outputs: out_ports.into_iter().map(|(n, _)| n).collect(),
            });
        };
        let (tx, rx) = mpsc::sync_channel(RX_QUEUE);
        let name = in_ports[ii].0.clone();
        // midir's ALSA backend already joins SysEx split across sequencer events.
        let in_conn = input
            .connect(
                &in_ports[ii].1,
                "axecontrol-rx",
                move |_, msg, _| {
                    if msg.first() == Some(&0xf0) {
                        let _ = tx.try_send(msg.to_vec());
                    }
                },
                (),
            )
            .map_err(midi_err)?;
        let out = output
            .connect(&out_ports[oi].1, "axecontrol-tx")
            .map_err(midi_err)?;
        Ok((
            MidirLink {
                out,
                _in: in_conn,
                rx,
            },
            name,
        ))
    }
}

impl Link for MidirLink {
    fn send(&mut self, frame: &[u8]) -> Result<(), LinkError> {
        self.out.send(frame).map_err(midi_err)
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        match self.rx.recv_timeout(timeout) {
            Ok(f) => Ok(Some(f)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(LinkError::Closed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractal_port_names_match() {
        assert!(is_fractal("Axe-Fx III:Axe-Fx III MIDI 1 24:0"));
        assert!(is_fractal("AXEFX"));
        assert!(is_fractal("Fractal Audio"));
        assert!(!is_fractal("Midi Through Port-0"));
    }
}
