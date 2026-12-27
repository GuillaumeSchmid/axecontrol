//! In-process stand-in for the unit: scripted replies for tests, or a .syx-backed
//! device for running the app without hardware (Task 9).

use super::link::{Link, LinkError};
use crate::codec::{axe3, preset, sysex};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Split concatenated SysEx into frames (each `F0 .. F7`); bytes outside a frame are dropped.
pub fn split_frames(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut cur: Option<Vec<u8>> = None;
    for &b in bytes {
        if b == 0xf0 {
            cur = Some(vec![b]);
        } else if let Some(f) = cur.as_mut() {
            f.push(b);
            if b == 0xf7 {
                out.extend(cur.take());
            }
        }
    }
    out
}

enum Mode {
    /// `(request, replies)`, each consumed by the first send equal to its request.
    #[cfg(test)]
    Script(Vec<(Vec<u8>, Vec<Vec<u8>>)>),
    /// Edit-buffer dump frames, the name read from it and the current scene.
    Preset {
        dump: Vec<Vec<u8>>,
        name: String,
        scene: u8,
    },
}

struct Inner {
    mode: Mode,
    pending: VecDeque<Vec<u8>>,
    sent: Vec<Vec<u8>>,
}

/// Cloning shares the state, so a test keeps a handle after boxing one into the driver.
#[derive(Clone)]
pub struct FakeLink(Arc<Mutex<Inner>>);

impl FakeLink {
    fn new(mode: Mode) -> Self {
        FakeLink(Arc::new(Mutex::new(Inner {
            mode,
            pending: VecDeque::new(),
            sent: Vec::new(),
        })))
    }

    #[cfg(test)]
    pub fn scripted(script: Vec<(Vec<u8>, Vec<Vec<u8>>)>) -> Self {
        Self::new(Mode::Script(script))
    }

    /// A unit holding the preset in `path` (a 0x77/0x78/0x79 dump): firmware 33.1,
    /// scene 0, tempo 120, preset 0 named as in the dump. Writes are accepted
    /// silently, as the device does; a preset rename and a scene switch stick.
    pub fn from_preset_file(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let d = preset::parse_preset_dump(&bytes, axe3::MODEL)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(Self::new(Mode::Preset {
            dump: split_frames(&bytes),
            name: preset::preset_name(&d),
            scene: 0,
        }))
    }

    #[cfg(test)]
    pub fn sent(&self) -> Vec<Vec<u8>> {
        self.0.lock().unwrap().sent.clone()
    }
}

/// Directory size of the owner's unit (fw 33.02): 0x2a answers status 0x05 from 512 on.
const DIRECTORY: u16 = 512;
const NAMES: &str = include_str!("../../tests/fixtures/axe3/preset-names.jsonl");

/// A preset-directory reply: preset 0 is the loaded dump (a rename sticks), the fixture's
/// captured names at their indexes, `<EMPTY>` elsewhere below `DIRECTORY`, status 5 past it.
fn directory_reply(index: u16, name: &str) -> Vec<u8> {
    let fixture = NAMES.lines().find_map(|l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        (v["c"] == index && v["status"] == 0).then(|| v["name"].as_str().map(String::from))?
    });
    let (status, name) = match index {
        0 => (0, name.to_string()),
        i if i >= DIRECTORY => (5, String::new()),
        _ => (0, fixture.unwrap_or_else(|| "<EMPTY>".into())),
    };
    let mut raw = [0x20u8; 32];
    raw[31] = 0;
    for (slot, b) in raw.iter_mut().zip(name.bytes().take(31)) {
        *slot = b;
    }
    let mut p = vec![
        axe3::SUB_PRESET_NAME,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        status,
        0,
        32,
        0,
    ];
    p.extend(sysex::pack_septets_chunked(&raw));
    sysex::build(axe3::MODEL, axe3::FN_PARAMETER_SETGET, &p)
}

fn preset_reply(frame: &[u8], dump: &[Vec<u8>], name: &mut String, scene: &mut u8) -> Vec<Vec<u8>> {
    let Some(f) = sysex::parse(frame) else {
        return vec![];
    };
    let reply = |func, payload: &[u8]| vec![sysex::build(axe3::MODEL, func, payload)];
    if frame == axe3::build_tuner_poll() {
        // what a real unit answers with no string played
        let p = [0x19, 0, 0x23, 0, 2, 0, 0, 0, 0x6e, 0x0d, 0x04, 0, 0, 0, 0];
        return reply(axe3::FN_PARAMETER_SETGET, &p);
    }
    match (f.model, f.func, f.payload) {
        (0x7f, 0x00, _) => reply(0x00, &[]),
        (axe3::MODEL, 0x08, _) => reply(0x08, &[33, 1]),
        (axe3::MODEL, axe3::FN_QUERY_PATCH_NAME, _) => {
            let mut p = vec![0, 0];
            p.extend(name.bytes().chain(std::iter::repeat(0x20)).take(32));
            reply(axe3::FN_QUERY_PATCH_NAME, &p)
        }
        (axe3::MODEL, axe3::FN_PARAMETER_SETGET, [axe3::SUB_PRESET_NAME, p @ ..]) => {
            let index = p.get(5..7).map_or(0, |c| sysex::decode14(c[0], c[1]));
            vec![directory_reply(index, name)]
        }
        // The foot controller's category colours: raw reads of Global parameters.
        (axe3::MODEL, axe3::FN_PARAMETER_SETGET, [axe3::SUB_RAW_VALUE, 0, p @ ..])
            if p.len() >= 4 && sysex::decode14(p[0], p[1]) == super::fc::GLOBAL =>
        {
            let Some(c) = super::fc::fake_category_color(sysex::decode14(p[2], p[3])) else {
                return vec![];
            };
            let mut r = vec![axe3::SUB_RAW_VALUE, 0];
            r.extend(&p[..4]);
            r.push(c);
            r.extend([0; 8]);
            reply(axe3::FN_PARAMETER_SETGET, &r)
        }
        (axe3::MODEL, axe3::FN_PARAMETER_SETGET, [sub @ (0x09 | 0x1a | 0x1b), 0, p @ ..])
            if p.len() >= 4
                && (sysex::decode14(p[0], p[1]) == super::fc::BLOCK
                    || axe3::NAM_EIDS.contains(&sysex::decode14(p[0], p[1]))) =>
        {
            let nam = axe3::NAM_EIDS.contains(&sysex::decode14(p[0], p[1]));
            // Foot controller (`fc::fake_text`): texts for reads, raw value 0, and an echo
            // for writes, whose text is empty. Silence for an id it has no text for.
            let pid = sysex::decode14(p[2], p[3]);
            let mut r = vec![*sub, 0];
            r.extend(&p[..4]);
            r.extend([0; 7]);
            if *sub == axe3::SUB_RAW_VALUE {
                r.extend([0, 0]);
                return reply(axe3::FN_PARAMETER_SETGET, &r);
            }
            let text = match *sub {
                0x09 => String::new(),
                // NAM Player 1 as in nam.mon.pcapng, with a model in its slot.
                _ if nam => match pid {
                    0 => "Plexi Crunch".into(),
                    1 => "0.0 dB".into(),
                    3 => "THRU".into(),
                    4 => "ENGAGED".into(),
                    15 => "470.0 pF".into(),
                    _ => String::new(),
                },
                _ => match super::fc::fake_text(pid) {
                    Some(t) => t,
                    None => return vec![],
                },
            };
            let mut raw = text.into_bytes();
            raw.resize(32, 0);
            r.extend([32, 0]);
            r.extend(sysex::pack_septets_chunked(&raw));
            reply(axe3::FN_PARAMETER_SETGET, &r)
        }
        (axe3::MODEL, axe3::FN_PARAMETER_SETGET, [axe3::SUB_STATE_READ, 0, p @ ..])
            if p.len() >= 4 && axe3::OUTPUT_EIDS.contains(&sysex::decode14(p[0], p[1])) =>
        {
            // Output meters: a steady -10 dB left, -12 dB right.
            let level: f32 = if p[2] == axe3::OUTPUT_VU_LEFT as u8 {
                0.1
            } else {
                0.063
            };
            let bits = level.to_bits();
            let mut r = vec![axe3::SUB_STATE_READ, 0];
            r.extend(&p[..4]);
            r.extend((0..5).map(|i| ((bits >> (7 * i)) & 0x7f) as u8));
            r.extend([0; 4]);
            reply(axe3::FN_PARAMETER_SETGET, &r)
        }
        (axe3::MODEL, axe3::FN_PARAMETER_SETGET, [sub @ (0x26 | 0x30..=0x38), 0, p @ ..])
            if p.len() >= 13 =>
        {
            // Saves and grid edits: answered like the unit (select echoes its cell, a free-id
            // query names the type's first block), but the dump does not change.
            let mut r = vec![*sub, 0];
            r.extend(&p[..9]);
            r.extend([0; 4]);
            if *sub == axe3::SUB_GRID_FREE_ID {
                let first = match p[4] {
                    axe3::BLOCK_TYPE_SHUNT => axe3::FIRST_SHUNT_ID,
                    t => axe3::BLOCK_TYPES
                        .iter()
                        .find(|b| b.0 == t)
                        .map_or(0, |b| b.1),
                };
                r[6..11].copy_from_slice(&[(first & 0x7f) as u8, (first >> 7) as u8, 0, 0, 0]);
            }
            reply(axe3::FN_PARAMETER_SETGET, &r)
        }
        (axe3::MODEL, axe3::FN_PARAMETER_SETGET, p) => {
            if let Some(n) = axe3::parse_set_preset_name(p) {
                *name = n; // a rename sticks; the dump keeps the old name
            }
            vec![]
        }
        (axe3::MODEL, axe3::FN_SET_GET_SCENE, [axe3::QUERY_SENTINEL, ..]) => {
            reply(axe3::FN_SET_GET_SCENE, &[*scene])
        }
        (axe3::MODEL, axe3::FN_SET_GET_SCENE, [s, ..]) => {
            *scene = s & 7;
            vec![]
        }
        (axe3::MODEL, axe3::FN_SET_GET_TEMPO, [axe3::QUERY_SENTINEL, ..]) => {
            reply(axe3::FN_SET_GET_TEMPO, &[120, 0])
        }
        (axe3::MODEL, axe3::FN_REQUEST_PRESET_DUMP, _) => dump.to_vec(),
        _ => vec![],
    }
}

impl Link for FakeLink {
    fn send(&mut self, frame: &[u8]) -> Result<(), LinkError> {
        let mut g = self.0.lock().unwrap();
        g.sent.push(frame.to_vec());
        let replies = match &mut g.mode {
            #[cfg(test)]
            Mode::Script(s) => match s.iter().position(|(req, _)| req == frame) {
                Some(i) => s.remove(i).1,
                None => vec![],
            },
            Mode::Preset { dump, name, scene } => preset_reply(frame, dump, name, scene),
        };
        g.pending.extend(replies);
        Ok(())
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        let next = self.0.lock().unwrap().pending.pop_front();
        if next.is_none() {
            std::thread::sleep(timeout); // silence, in real time
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_rename_sticks_in_name_query() {
        let mut fake = FakeLink::from_preset_file("tests/fixtures/axe3/gift-of-tone.syx").unwrap();
        fake.send(&axe3::build_set_preset_name("X")).unwrap();
        fake.send(&axe3::build_query_patch_name()).unwrap();
        let reply = fake.recv(Duration::ZERO).unwrap().unwrap();
        assert_eq!(axe3::parse_patch_name(&reply), Some((0, "X".into())));
    }

    #[test]
    fn scene_switch_sticks_in_scene_query() {
        let mut fake = FakeLink::from_preset_file("tests/fixtures/axe3/gift-of-tone.syx").unwrap();
        fake.send(&axe3::build_set_scene(3)).unwrap();
        assert_eq!(fake.recv(Duration::ZERO).unwrap(), None); // a write has no reply
        fake.send(&axe3::build_get_scene()).unwrap();
        let reply = fake.recv(Duration::ZERO).unwrap().unwrap();
        assert_eq!(axe3::parse_scene(&reply), Some(3));
    }

    #[test]
    fn directory_serves_fixture_names_then_ends_at_512() {
        let mut fake = FakeLink::from_preset_file("tests/fixtures/axe3/gift-of-tone.syx").unwrap();
        let mut name = |i| {
            fake.send(&axe3::build_query_preset_name(i)).unwrap();
            axe3::parse_preset_name(&fake.recv(Duration::ZERO).unwrap().unwrap()).unwrap()
        };
        assert_eq!(name(0), Ok((0, "Devs Gift Of Tone".into())));
        assert_eq!(name(2), Ok((0, "Still Blue".into())));
        assert_eq!(name(300), Ok((0, "<EMPTY>".into())));
        assert_eq!(name(512), Err(5));
    }
}
