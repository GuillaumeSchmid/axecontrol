//! Foot controller (FC-6, FC-12) layouts, read from the unit's Footcontroller block (199).
//! Not upstream: the parameter ids come from Axe-Edit III reading them on fw 33.02
//! (assets/nam.mon.pcapng, protocol-analysis.md 4.21). Writes are the typed set the unit
//! echoes with the new value's text; only the fields Axe-Edit III was seen writing
//! (assets/fcedit.mon.pcapng) can be written: Tap and Hold category, Tap function, ring
//! colour, layout name, and the layout the FC shows.
//!
//! A layout has 12 switches, each with a Tap and a Hold function. Parameter
//! `base + layout * 12 + switch` (both from 0) holds one field of one switch; layout names
//! are 32-byte text parameters 32 ids apart. Layout 9 is the Master Layout Menu.

use super::driver::{Axe3Driver, DriverError};

pub const BLOCK: u16 = 199;
pub const GLOBAL: u16 = 1;
pub const LAYOUTS: usize = 9;
pub const SWITCHES: usize = 12;
const TAP_CATEGORY: u16 = 0;
const TAP_FUNCTION: u16 = 108;
const HOLD_CATEGORY: u16 = 972;
const HOLD_FUNCTION: u16 = 1080;
const COLOR: u16 = 4618;
/// The layout the foot controller shows, 0 – 8: Axe-Edit III writes it when a layout is
/// picked in its editor, and every 3 s while one stays picked.
const CURRENT_LAYOUT: u16 = 5602;
/// The 12 mini-display texts of the layout the FC shows (`Comp 1`, `Scene 1`, preset names).
const LABELS: u16 = 5603;
const NAME: u16 = 1944;
const NAME_STRIDE: u16 = 32;
/// The FC manual's limit for a layout name (p. 24).
pub const NAME_MAX: usize = 10;

/// The category list, the same for Tap and Hold: the enum labels of params 0 and 972
/// (sub 0x1F, fcedit.mon.pcapng, fw 33.02).
pub const CATEGORIES: [&str; 14] = [
    "Unassigned",
    "Bank",
    "Preset",
    "Scene",
    "Effect",
    "Utility",
    "Layout",
    "Control Switch",
    "Looper",
    "Per-Preset",
    "View",
    "Setlist",
    "Song",
    "Song Section",
];

/// Ring colours by index, as the unit names them when each is written
/// (colors.mon.pcapng, fw 33.02).
pub const COLORS: [&str; 13] = [
    "Default",
    "Red",
    "Orange",
    "Yellow",
    "Green",
    "Blue",
    "Cyan",
    "Purple",
    "White",
    "Pink",
    "Teal",
    "Yellow-Green",
    "Off",
];

/// Global parameters (block 1) holding the ring colour, an index into `COLORS`, that a
/// category (an index into `CATEGORIES`) gives a switch left at `Default`
/// (assets/footswitch-protocol.md 6.2), in id order: later firmwares added the last ones.
const CATEGORY_COLORS: [(usize, u16); 11] = [
    (1, 6105),
    (2, 6106),
    (3, 6107),
    (4, 6108),
    (5, 6109),
    (6, 6110),
    (7, 6111),
    (10, 7502),
    (11, 14645),
    (12, 14646),
    (13, 14647),
];

/// What a switch does on a tap or a hold, as the unit's text (`Scene`, `Select`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Action {
    pub category: String,
    pub function: String,
}

impl Action {
    pub fn is_assigned(&self) -> bool {
        !self.category.is_empty() && self.category != "Unassigned"
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Switch {
    pub tap: Action,
    pub hold: Action,
    /// Ring colour, as the unit's text (`Default`, `Red`).
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub name: String,
    /// `SWITCHES` entries: 1 – 6 the bottom row of an FC-12, 7 – 12 the top row.
    pub switches: Vec<Switch>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FcConfig {
    pub layouts: Vec<Layout>,
    /// What the FC shows, when known (`read_shown`).
    pub shown: Option<Shown>,
    /// Default ring colour per category, indices into `COLORS`; 0 when the unit gives none.
    pub category_colors: [u8; CATEGORIES.len()],
}

impl FcConfig {
    /// The colour of a switch's ring, a name of `COLORS`: its own, else its Tap function's.
    /// `Default` when neither is known.
    pub fn ring_color<'a>(&self, sw: &'a Switch) -> &'a str {
        match sw.color.as_str() {
            "" | "Default" => self.default_color(&sw.tap),
            own => own,
        }
    }

    /// The colour a function gives a ring left at `Default`. Looper colours are fixed per
    /// function, as Axe-Edit III draws them. ponytail: a Per-Preset switch takes the colour
    /// of the preset's own switch, which is not read; it stays `Default` until block 200 is.
    pub fn default_color(&self, a: &Action) -> &'static str {
        if !a.is_assigned() {
            return "Off";
        }
        if a.category == "Looper" {
            return match a.function.as_str() {
                "Record" => "Red",
                "Play/Stop" => "Green",
                "Reverse" => "Orange",
                "Once" => "Blue",
                "Undo/Erase" => "Purple",
                "Half Speed" => "Pink",
                _ => COLORS[0],
            };
        }
        let index = CATEGORIES
            .iter()
            .position(|c| *c == a.category)
            .map_or(0, |c| usize::from(self.category_colors[c]));
        COLORS.get(index).copied().unwrap_or(COLORS[0])
    }
}

/// The default ring colour of each category. The first parameter the unit does not answer
/// ends the read: an older firmware may lack the later categories.
fn read_category_colors(d: &mut Axe3Driver) -> Result<[u8; CATEGORIES.len()], DriverError> {
    let mut colors = [0; CATEGORIES.len()];
    for (category, pid) in CATEGORY_COLORS {
        match d.raw_value(GLOBAL, pid) {
            Ok(v) => {
                colors[category] = u8::try_from(v)
                    .ok()
                    .filter(|&c| usize::from(c) < COLORS.len())
                    .unwrap_or(0);
            }
            Err(DriverError::Timeout(_)) => break,
            Err(e) => return Err(e),
        }
    }
    Ok(colors)
}

/// The layout the foot controller shows and its 12 mini-display texts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub layout: usize,
    pub labels: Vec<String>,
}

/// The layout the FC shows and its mini-display texts. `None` when the unit does not say
/// which layout it shows.
pub fn read_shown(d: &mut Axe3Driver) -> Result<Option<Shown>, DriverError> {
    let labels = (0..SWITCHES as u16)
        .map(|i| d.value_text(BLOCK, LABELS + i))
        .collect::<Result<Vec<_>, _>>()?;
    let layout = d
        .value_text(BLOCK, CURRENT_LAYOUT)?
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|&l| l < LAYOUTS);
    Ok(layout.map(|layout| Shown { layout, labels }))
}

/// The parameter id of field `base` for `switch` of `layout`.
fn pid(base: u16, layout: usize, switch: usize) -> u16 {
    base + (layout * SWITCHES + switch) as u16
}

/// Parameters the driver lets through `fc_set`: the fields seen written.
pub fn is_writable(p: u16) -> bool {
    let table = |base: u16| (base..base + (LAYOUTS * SWITCHES) as u16).contains(&p);
    table(TAP_CATEGORY)
        || table(TAP_FUNCTION)
        || table(HOLD_CATEGORY)
        || table(COLOR)
        || p == CURRENT_LAYOUT
        || (NAME..NAME + LAYOUTS as u16 * NAME_STRIDE).contains(&p)
}

/// One user edit of the FC settings.
#[derive(Clone, Debug, PartialEq)]
pub enum FcEdit {
    /// Tap (or Hold) category of a switch, an index into `CATEGORIES`.
    Category {
        layout: usize,
        switch: usize,
        hold: bool,
        index: u16,
    },
    /// The Tap function one step on (`up`) or back in the category's list.
    TapFunction {
        layout: usize,
        switch: usize,
        up: bool,
    },
    /// Ring colour, an index into `COLORS`.
    Color {
        layout: usize,
        switch: usize,
        index: u16,
    },
    /// Layout name, printable ASCII up to `NAME_MAX` characters.
    Name { layout: usize, name: String },
    /// Show this layout on the foot controller.
    ShowLayout { layout: usize },
}

impl FcEdit {
    /// Whether the edit changes the stored layouts, so they must be read back.
    pub fn changes_layouts(&self) -> bool {
        !matches!(self, FcEdit::ShowLayout { .. })
    }
}

/// The writes for a layout name, as Axe-Edit III sends them: one character code per
/// parameter, then zeros to the 32-character field's end. `None` for a name the unit could
/// not show.
pub fn name_writes(layout: usize, name: &str) -> Option<Vec<(u16, u16)>> {
    if layout >= LAYOUTS
        || name.len() > NAME_MAX
        || !name.bytes().all(|b| (0x20..0x7f).contains(&b))
    {
        return None;
    }
    let base = NAME + layout as u16 * NAME_STRIDE;
    let codes = name.bytes().map(u16::from).chain(std::iter::repeat(0));
    Some((base..base + NAME_STRIDE).zip(codes).collect())
}

/// Sends one edit. The unit echoes every write; a missing echo stops it.
pub fn apply(d: &mut Axe3Driver, e: &FcEdit) -> Result<(), DriverError> {
    let bad = DriverError::InvalidArgument;
    let at = |layout: usize, switch: usize| {
        (layout < LAYOUTS && switch < SWITCHES)
            .then_some(())
            .ok_or(bad("no such switch"))
    };
    match *e {
        FcEdit::Category {
            layout,
            switch,
            hold,
            index,
        } => {
            at(layout, switch)?;
            if usize::from(index) >= CATEGORIES.len() {
                return Err(bad("no such category"));
            }
            let base = if hold { HOLD_CATEGORY } else { TAP_CATEGORY };
            d.fc_set(pid(base, layout, switch), index)?;
        }
        FcEdit::TapFunction { layout, switch, up } => {
            at(layout, switch)?;
            let p = pid(TAP_FUNCTION, layout, switch);
            let index = d.raw_value(BLOCK, p)?;
            let (position, _) = d.value(BLOCK, p)?;
            // ponytail: the list's length is unknown; the unit's position 0..1 tells the
            // last entry. From the first entry of a list one step on is tried as asked.
            let next = match up {
                true if position >= 1.0 => return Err(bad("last function of the category")),
                true => index + 1,
                false if index == 0 => return Err(bad("first function of the category")),
                false => index - 1,
            };
            let next = u16::try_from(next).map_err(|_| bad("function index"))?;
            d.fc_set(p, next)?;
        }
        FcEdit::Color {
            layout,
            switch,
            index,
        } => {
            at(layout, switch)?;
            if usize::from(index) >= COLORS.len() {
                return Err(bad("no such colour"));
            }
            d.fc_set(pid(COLOR, layout, switch), index)?;
        }
        FcEdit::ShowLayout { layout } => {
            if layout >= LAYOUTS {
                return Err(bad("no such layout"));
            }
            d.fc_set(CURRENT_LAYOUT, layout as u16)?;
        }
        FcEdit::Name { layout, ref name } => {
            for (p, code) in name_writes(layout, name).ok_or(bad("layout name"))? {
                d.fc_set(p, code)?;
            }
        }
    }
    Ok(())
}

/// Every layout, 549 value reads, then what the FC shows and the category colours. The first
/// unanswered read of a layout stops it.
pub fn read(d: &mut Axe3Driver) -> Result<FcConfig, DriverError> {
    let mut text = |p| d.value_text(BLOCK, p);
    let mut layouts = Vec::with_capacity(LAYOUTS);
    for l in 0..LAYOUTS {
        let name = text(NAME + l as u16 * NAME_STRIDE)?.trim().to_string();
        let mut switches = Vec::with_capacity(SWITCHES);
        for s in 0..SWITCHES {
            let mut action = |cat, func| -> Result<Action, DriverError> {
                Ok(Action {
                    category: text(pid(cat, l, s))?,
                    function: text(pid(func, l, s))?,
                })
            };
            let tap = action(TAP_CATEGORY, TAP_FUNCTION)?;
            let hold = action(HOLD_CATEGORY, HOLD_FUNCTION)?;
            let color = text(pid(COLOR, l, s))?;
            switches.push(Switch { tap, hold, color });
        }
        layouts.push(Layout { name, switches });
    }
    let shown = read_shown(d)?;
    let category_colors = read_category_colors(d)?;
    Ok(FcConfig {
        layouts,
        shown,
        category_colors,
    })
}

/// The raw value the fake unit answers for a category colour: the owner's unit in
/// nam.mon.pcapng.
pub fn fake_category_color(pid: u16) -> Option<u8> {
    let i = CATEGORY_COLORS.iter().position(|c| c.1 == pid)?;
    Some([2, 4, 1, 6, 5, 3, 9, 0, 2, 4, 1][i])
}

/// The text the fake unit answers for an FC parameter: layout `n` named `LAYOUT n`, its
/// switches selecting scenes on tap and the tuner on hold for switch 1, nothing else.
pub fn fake_text(pid: u16) -> Option<String> {
    if pid == CURRENT_LAYOUT {
        return Some("0".into());
    }
    if (LABELS..LABELS + SWITCHES as u16).contains(&pid) {
        return Some(format!("Scene {}", pid - LABELS + 1));
    }
    let field = |base: u16| {
        (base..base + (LAYOUTS * SWITCHES) as u16)
            .contains(&pid)
            .then(|| usize::from(pid - base) % SWITCHES)
    };
    if (NAME..NAME + LAYOUTS as u16 * NAME_STRIDE).contains(&pid)
        && (pid - NAME).is_multiple_of(NAME_STRIDE)
    {
        return Some(format!("LAYOUT {}", (pid - NAME) / NAME_STRIDE + 1));
    }
    if field(COLOR).is_some() {
        return Some("Default".into());
    }
    let text = match () {
        _ if field(TAP_CATEGORY).is_some() => "Scene",
        _ if field(TAP_FUNCTION).is_some() => "Select",
        _ if field(HOLD_CATEGORY) == Some(0) => "Utility",
        _ if field(HOLD_FUNCTION) == Some(0) => "Tuner",
        _ if field(HOLD_CATEGORY).is_some() => "Unassigned",
        _ if field(HOLD_FUNCTION).is_some() => "--",
        _ => return None,
    };
    Some(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    use crate::device::fake::FakeLink;

    #[test]
    fn param_ids_follow_axe_edit_reads() {
        // nam.mon.pcapng: layout 2 switch 1 tap category = 12, its hold function = 1092
        assert_eq!(pid(TAP_CATEGORY, 1, 0), 12);
        assert_eq!(pid(HOLD_FUNCTION, 1, 0), 1092);
        assert_eq!(pid(TAP_FUNCTION, 8, 11), 215);
        assert_eq!(NAME + 8 * NAME_STRIDE, 2200); // `MstrLayout`
    }

    #[test]
    fn reads_every_layout_and_stops_at_the_first_silence() {
        let fake = FakeLink::from_preset_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/axe3/gift-of-tone.syx"
        ))
        .unwrap();
        let mut d = Axe3Driver::new(Box::new(fake), catalog::axe3(), Default::default());
        let cfg = read(&mut d).unwrap();
        assert_eq!(cfg.layouts.len(), LAYOUTS);
        assert_eq!(cfg.layouts[8].name, "LAYOUT 9");
        let sw = &cfg.layouts[0].switches[0];
        assert_eq!(cfg.ring_color(sw), "Red"); // Scene, from Global 6107
        assert_eq!(
            (sw.tap.category.as_str(), sw.hold.function.as_str()),
            ("Scene", "Tuner")
        );
        assert!(!cfg.layouts[0].switches[1].hold.is_assigned());

        let silent = FakeLink::scripted(vec![]);
        let mut d = Axe3Driver::new(Box::new(silent), catalog::axe3(), Default::default());
        assert!(matches!(read(&mut d), Err(DriverError::Timeout(_))));
    }

    #[test]
    fn a_ring_shows_its_own_colour_then_the_tap_functions() {
        let mut cfg = FcConfig::default();
        for (category, pid) in CATEGORY_COLORS {
            cfg.category_colors[category] = fake_category_color(pid).unwrap();
        }
        let ring = |color: &str, category: &str, function: &str| {
            let sw = Switch {
                tap: Action {
                    category: category.into(),
                    function: function.into(),
                },
                color: color.into(),
                ..Default::default()
            };
            cfg.ring_color(&sw).to_string()
        };
        assert_eq!(ring("Default", "Bank", "Select"), "Orange");
        assert_eq!(ring("Default", "Song Section", "Select"), "Red");
        assert_eq!(ring("Teal", "Bank", "Select"), "Teal");
        assert_eq!(ring("Off", "Bank", "Select"), "Off");
        assert_eq!(ring("Default", "Looper", "Once"), "Blue");
        assert_eq!(ring("Default", "Unassigned", "--"), "Off");
        assert_eq!(ring("Default", "View", "Select"), "Default");
        assert_eq!(ring("Default", "Per-Preset", "Placeholder"), "Default");
    }

    #[test]
    fn category_colours_end_at_the_first_silence() {
        let reply = |pid: u16, v: u8| {
            let [lo, hi] = [(pid & 0x7f) as u8, (pid >> 7) as u8];
            let p = [0x1b, 0, 1, 0, lo, hi, v, 0, 0, 0, 0, 0, 0, 0, 0];
            let frame = crate::codec::sysex::build(crate::codec::axe3::MODEL, 0x01, &p);
            (crate::codec::axe3::build_raw_value(1, pid), vec![frame])
        };
        // 6106 answers a colour that does not exist, 6107 nothing
        let fake = FakeLink::scripted(vec![reply(6105, 2), reply(6106, 99)]);
        let mut d = Axe3Driver::new(Box::new(fake), catalog::axe3(), Default::default());
        let colors = read_category_colors(&mut d).unwrap();
        assert_eq!(colors[..4], [0, 2, 0, 0]);
    }

    #[test]
    fn writes_cover_only_the_fields_seen_written() {
        assert!(is_writable(90)); // layout 8 switch 7 tap category
        assert!(is_writable(198)); // its tap function
        assert!(is_writable(1062)); // its hold category
        assert!(is_writable(4708)); // its ring colour
        assert!(is_writable(2168) && is_writable(2199)); // layout 8 name
        assert!(!is_writable(1170)); // a hold function: not seen written
        assert!(!is_writable(864)); // a value
        assert!(is_writable(5602)); // the layout shown
        assert!(!is_writable(5603)); // a mini-display text
    }

    #[test]
    fn a_layout_name_is_one_code_per_character_then_zeros() {
        // fcedit.mon.pcapng: layout 8 renamed `test`, 2168..2199
        let w = name_writes(7, "test").unwrap();
        assert_eq!(w.len(), 32);
        assert_eq!(
            w[..5],
            [
                (2168, 116),
                (2169, 101),
                (2170, 115),
                (2171, 116),
                (2172, 0)
            ]
        );
        assert_eq!(w[31], (2199, 0));
        assert_eq!(name_writes(7, "much too long"), None);
        assert_eq!(name_writes(7, "caf\u{e9}"), None);
        assert_eq!(name_writes(9, "x"), None);
    }

    #[test]
    fn edits_are_checked_before_anything_is_sent() {
        let fake = FakeLink::scripted(vec![]);
        let mut d = Axe3Driver::new(Box::new(fake.clone()), catalog::axe3(), Default::default());
        for e in [
            FcEdit::Category {
                layout: 9,
                switch: 0,
                hold: false,
                index: 1,
            },
            FcEdit::Category {
                layout: 0,
                switch: 0,
                hold: true,
                index: 14,
            },
            FcEdit::Color {
                layout: 0,
                switch: 12,
                index: 1,
            },
            FcEdit::Name {
                layout: 0,
                name: "far too long".into(),
            },
        ] {
            assert!(
                matches!(apply(&mut d, &e), Err(DriverError::InvalidArgument(_))),
                "{e:?}"
            );
        }
        assert!(fake.sent().is_empty());
        assert!(matches!(
            d.fc_set(864, 4),
            Err(DriverError::NotWritable { eid: 199, pid: 864 })
        ));
    }

    #[test]
    fn a_function_step_reads_the_index_then_writes_the_next() {
        let fake = FakeLink::from_preset_file(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/axe3/gift-of-tone.syx"
        ))
        .unwrap();
        let mut d = Axe3Driver::new(Box::new(fake.clone()), catalog::axe3(), Default::default());
        let up = FcEdit::TapFunction {
            layout: 0,
            switch: 0,
            up: true,
        };
        apply(&mut d, &up).unwrap();
        let sent = fake.sent();
        assert_eq!(
            sent.last(),
            Some(&crate::codec::axe3::build_set_param(BLOCK, 108, 1))
        );
        // index 0: no step back
        let down = FcEdit::TapFunction {
            layout: 0,
            switch: 0,
            up: false,
        };
        assert!(matches!(
            apply(&mut d, &down),
            Err(DriverError::InvalidArgument(_))
        ));
        assert_eq!(fake.sent().len(), sent.len() + 2, "only the two reads");
    }
}
