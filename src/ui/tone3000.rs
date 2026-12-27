//! TONE3000 panel, shown under a selected NAM block: sign-in, the tone lists, a tone's
//! models, download and `.syx` export. Laid out after TONE3000's design requirements
//! (https://www.tone3000.com/api, "Design Requirements"): a partnership splash before the
//! sign-in, list views with gear, format and creator, a tone view with a model selector,
//! and a persistent "Browse TONE3000" button for the Select flow.
//!
//! A downloaded model goes to the unit on an explicit click: audition on the volatile NAM
//! Scratch Pad, or install to a user slot after a confirmation. The transfer format comes
//! from a static analysis of Axe-Edit III only (protocol-analysis.md 4.23); the unit's
//! answers are shown, and the Capture panel records the exchange for checking.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::{ACCENT, AMBER, CORAL};
use crate::codec::{axe3, nam};
use crate::device::worker::Command;
use crate::tone3000::{self as t3k, List, Model, T3kCommand, T3kEvent, Tone, User};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

/// NAM Player 1 and 2 (type 60, protocol-analysis.md 4.20).
pub const NAM_EIDS: std::ops::RangeInclusive<u16> = 206..=207;

struct Link {
    tx: Sender<T3kCommand>,
    rx: Receiver<T3kEvent>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct T3kUi {
    /// The client thread, started the first time the panel shows.
    link: Option<Link>,
    /// `None` until the thread reports its stored settings.
    client_id: Option<String>,
    key_buf: String,
    signed_in: bool,
    user: Option<User>,
    list: Option<List>,
    tones: Vec<Tone>,
    tone: Option<(Tone, Vec<Model>)>,
    model: usize,
    loaded: Option<(Model, PathBuf, Result<Box<nam::NamModel>, String>)>,
    busy: Option<String>,
    /// The sign-in page of the running sign-in, to open again.
    sign_in_url: Option<String>,
    note: Option<(bool, String)>,
    /// Install target, one-based as the unit's NAM manager shows it.
    slot: u16,
    /// The install waits for a second click: it overwrites the slot.
    confirm: Option<(u16, String)>,
    /// The model last loaded without a click, so a failed load is not retried every frame.
    auto: Option<u64>,
    /// The NAM slot name last looked up among the downloads, and what was found.
    installed: Option<(String, Option<t3k::Found>)>,
}

impl T3kUi {
    fn send(&self, c: T3kCommand) {
        if let Some(l) = &self.link {
            let _ = l.tx.send(c);
        }
    }

    fn drain(&mut self) {
        let Some(l) = &self.link else { return };
        while let Ok(ev) = l.rx.try_recv() {
            match ev {
                T3kEvent::State {
                    client_id,
                    signed_in,
                } => {
                    if self.client_id.is_none() {
                        self.key_buf.clone_from(&client_id);
                    }
                    self.client_id = Some(client_id);
                    self.signed_in = signed_in;
                    if !signed_in {
                        self.user = None;
                    }
                }
                T3kEvent::User(u) => {
                    self.user = Some(u);
                    if self.list.is_none() {
                        self.list = Some(List::Favorited);
                        let _ = l.tx.send(T3kCommand::List(List::Favorited));
                    }
                }
                T3kEvent::Tones(list, t) => {
                    if self.list == Some(list) {
                        self.tones = t;
                    }
                }
                T3kEvent::Tone(t, m) => {
                    self.tone = Some((t, m));
                    self.model = 0;
                    self.loaded = None;
                }
                T3kEvent::Model {
                    model,
                    path,
                    parsed,
                } => {
                    self.loaded = Some((model, path, parsed));
                    self.confirm = None;
                }
                T3kEvent::Busy(b) => {
                    if b.is_none() {
                        self.sign_in_url = None;
                    }
                    self.busy = b;
                }
                T3kEvent::SignInUrl(u) => self.sign_in_url = Some(u),
                T3kEvent::Installed(name, found) => self.installed = Some((name, found)),
                T3kEvent::Error(e) => self.note = Some((true, e)),
            }
        }
    }
}

/// The panel for NAM block `eid`, or nothing for another block.
pub fn show(ui: &mut egui::Ui, t: &mut T3kUi, eid: u16, st: &mut AppState, dev: &Sender<Command>) {
    if !NAM_EIDS.contains(&eid) {
        return;
    }
    if t.link.is_none() {
        let ctx = ui.ctx().clone();
        let (tx, rx, cancel) = t3k::spawn(move || ctx.request_repaint());
        t.link = Some(Link { tx, rx, cancel });
    }
    t.drain();
    installed(ui, t, eid, st, dev);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("TONE3000")
                .heading()
                .strong()
                .color(ACCENT),
        );
        ui.label(format!("NAM Player {}", eid - NAM_EIDS.start() + 1));
        if let Some(u) = &t.user {
            ui.label(egui::RichText::new(format!("@{}", u.username)).weak())
                .test_id("t3k.user");
        }
        if let Some(b) = &t.busy {
            ui.spinner();
            ui.label(b);
            if b.contains("sign-in")
                && ui.button("Cancel").test_id("t3k.cancel").clicked()
                && let Some(l) = &t.link
            {
                l.cancel.store(true, Ordering::Relaxed);
            }
        }
    });
    if let Some(url) = &t.sign_in_url {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(
                    "Finish in the browser tab TONE3000 opened: sign in there (it has its own \
                     sign-in, apart from the website's), and when browsing, open a tone and \
                     press Select. No tab?",
                )
                .color(AMBER),
            );
            ui.hyperlink_to("Open the sign-in page", url)
                .on_hover_text(url)
                .test_id("t3k.sign_in_url");
        });
    }
    if let Some((err, n)) = &t.note {
        ui.label(egui::RichText::new(n).color(if *err { CORAL } else { AMBER }))
            .test_id("t3k.note");
    }
    let Some(client_id) = t.client_id.clone() else {
        ui.spinner();
        return;
    };
    if client_id.trim().is_empty() || !t.signed_in {
        splash(ui, t, &client_id);
        return;
    }
    ui.horizontal(|ui| {
        let idle = t.busy.is_none();
        if ui
            .add_enabled(idle, egui::Button::new("Browse TONE3000"))
            .on_hover_text("Pick a tone on tone3000.com; it opens here")
            .test_id("t3k.browse")
            .clicked()
        {
            t.note = None;
            t.send(T3kCommand::SignIn { select: true });
        }
        ui.separator();
        for (i, l) in List::ALL.into_iter().enumerate() {
            if ui
                .selectable_label(t.list == Some(l), l.label())
                .test_id(format!("t3k.list.{i}"))
                .clicked()
            {
                t.list = Some(l);
                t.tones.clear();
                t.send(T3kCommand::List(l));
            }
        }
        ui.separator();
        if ui.button("Sign out").test_id("t3k.sign_out").clicked() {
            t.send(T3kCommand::SignOut);
            t.tones.clear();
            t.tone = None;
        }
    });
    ui.horizontal_top(|ui| {
        tone_list(ui, t);
        ui.separator();
        tone_view(ui, t, st, dev);
    });
}

/// What the block holds: the unit's values for it (read once per selection and preset
/// re-read), and the model's details when it was downloaded here.
fn installed(ui: &mut egui::Ui, t: &mut T3kUi, eid: u16, st: &mut AppState, dev: &Sender<Command>) {
    if st.is_connected() && st.nam_asked != Some(eid) && dev.send(Command::ReadNam(eid)).is_ok() {
        st.nam_asked = Some(eid);
    }
    let Some((_, texts)) = st.nam_block.as_ref().filter(|b| b.0 == eid) else {
        return;
    };
    let name = texts
        .iter()
        .find(|p| p.0 == 0)
        .map_or("", |p| p.1.trim())
        .to_string();
    ui.horizontal(|ui| {
        ui.label("Model in this block:");
        let shown = if name.is_empty() || name == "<EMPTY>" {
            "none (empty slot)"
        } else {
            name.as_str()
        };
        ui.label(egui::RichText::new(shown).strong().size(16.0))
            .test_id("nam.model");
    });
    // ponytail: the unit gives no param names and Axe-Edit's NAM page is not in its
    // layouts; show the values by id until the names are found (cache section 60?).
    let rest: Vec<_> = texts
        .iter()
        .filter(|p| p.0 != 0 && !p.1.trim().is_empty())
        .collect();
    if !rest.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (pid, text) in rest {
                ui.label(egui::RichText::new(format!("#{pid}")).weak());
                ui.label(text.trim());
                ui.add_space(8.0);
            }
        });
    }
    if name.is_empty() || name == "<EMPTY>" {
        return;
    }
    if t.installed.as_ref().is_none_or(|i| i.0 != name) {
        t.installed = Some((name.clone(), None));
        t.send(T3kCommand::Identify(name.clone()));
        return;
    }
    let Some((_, Some(found))) = &t.installed else {
        ui.label(egui::RichText::new("Not among the models downloaded here: no details.").weak());
        return;
    };
    let (m, nm) = found.as_ref();
    let field = |i: usize| Some(nm.text[i].as_str()).filter(|s| !s.is_empty());
    egui::Grid::new(("nam.details", eid))
        .num_columns(2)
        .show(ui, |ui| {
            let rows = [
                ("TONE3000 model", Some(m.name.as_str())),
                ("Modeled by", field(1)),
                ("Gear", field(2).or(field(3))),
                ("Gear model", field(3).filter(|_| field(2).is_some())),
                ("Gear type", field(4)),
                ("Tone type", field(5)),
                ("Trained with", field(6)),
            ];
            for (k, v) in rows {
                if let Some(v) = v {
                    ui.label(egui::RichText::new(k).weak());
                    ui.label(v);
                    ui.end_row();
                }
            }
            ui.label(egui::RichText::new("Loudness / gain").weak());
            ui.label(format!("{:.1} dB / {:.2}", nm.levels[0], nm.levels[1]));
            ui.end_row();
        });
    if m.tone_id != 0
        && ui
            .button("Show the tone")
            .on_hover_text("Open its TONE3000 tone below")
            .test_id("nam.show_tone")
            .clicked()
    {
        t.send(T3kCommand::Open(m.tone_id));
    }
}

/// Before sign-in: the partnership copy TONE3000 asks for, and the publishable key.
fn splash(ui: &mut egui::Ui, t: &mut T3kUi, client_id: &str) {
    ui.label(
        "AxeControl works with TONE3000 to give you access to a massive library of Neural Amp \
         Modeler (NAM) captures and IRs of real analog gear, created by a global community of \
         musicians.",
    );
    ui.horizontal(|ui| {
        ui.label("Publishable key:");
        ui.add(
            egui::TextEdit::singleline(&mut t.key_buf)
                .id_salt("t3k.key")
                .desired_width(320.0),
        )
        .on_hover_text("Your TONE3000 publishable key (t3k_pub_...) for AxeControl")
        .test_id("t3k.key");
        ui.hyperlink_to("create one in TONE3000 settings", t3k::SETTINGS_URL);
    });
    let key = t.key_buf.trim().to_string();
    let ok = key.starts_with("t3k_pub_");
    if ui
        .add_enabled(ok && t.busy.is_none(), egui::Button::new("Continue"))
        .on_hover_text("Sign in on tone3000.com in your browser")
        .on_disabled_hover_text("Enter a publishable key (t3k_pub_...) first")
        .test_id("t3k.continue")
        .clicked()
    {
        t.note = None;
        if key != client_id {
            t.send(T3kCommand::SetClientId(key));
        }
        t.send(T3kCommand::SignIn { select: false });
    }
}

fn tone_list(ui: &mut egui::Ui, t: &mut T3kUi) {
    ui.vertical(|ui| {
        ui.set_width(360.0);
        egui::ScrollArea::vertical()
            .id_salt("t3k.tones")
            .max_height(320.0)
            .show(ui, |ui| {
                if t.tones.is_empty() && t.busy.is_none() {
                    ui.label(egui::RichText::new("No NAM tones here.").weak());
                }
                let mut open = None;
                for (i, tone) in t.tones.iter().enumerate() {
                    let line = format!(
                        "{}\n{} · {} · @{}",
                        tone.title,
                        t3k::gear_label(&tone.gear),
                        t3k::format_label(&tone.format),
                        tone.user.username
                    );
                    let on = t.tone.as_ref().is_some_and(|(x, _)| x.id == tone.id);
                    if ui
                        .selectable_label(on, line)
                        .test_id(format!("t3k.tone.{i}"))
                        .clicked()
                    {
                        open = Some(tone.id);
                    }
                }
                if let Some(id) = open {
                    t.send(T3kCommand::Open(id));
                }
                ui.hyperlink_to("Discover more on TONE3000", t3k::BASE);
            });
    });
}

fn tone_view(ui: &mut egui::Ui, t: &mut T3kUi, st: &mut AppState, dev: &Sender<Command>) {
    let Some((tone, models)) = &t.tone else {
        ui.label(egui::RichText::new("Pick a tone.").weak());
        return;
    };
    ui.vertical(|ui| {
        ui.label(egui::RichText::new(&tone.title).strong().size(16.0));
        ui.horizontal(|ui| {
            ui.label(t3k::gear_label(&tone.gear));
            ui.label(t3k::format_label(&tone.format));
            ui.label(format!("@{}", tone.user.username));
            if tone.user.display_name.is_some() {
                ui.label(egui::RichText::new(tone.user.shown()).weak());
            }
            if !tone.url.is_empty() {
                ui.hyperlink_to("Open on TONE3000", &tone.url);
            }
        });
        if let Some(d) = tone.description.as_deref().filter(|d| !d.is_empty()) {
            egui::CollapsingHeader::new("Description")
                .id_salt(("t3k.desc", tone.id))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(120.0)
                        .show(ui, |ui| ui.label(d));
                });
        }
        if models.is_empty() {
            ui.label(egui::RichText::new("No NAM A2 models in this tone.").color(AMBER));
            return;
        }
        let mut pick = t.model.min(models.len() - 1);
        ui.horizontal(|ui| {
            ui.label("Model");
            egui::ComboBox::from_id_salt("t3k.model")
                .selected_text(&models[pick].name)
                .show_index(ui, &mut pick, models.len(), |i| models[i].name.clone())
                .test_id("t3k.model");
        });
        if pick != t.model {
            t.model = pick;
            t.loaded = None;
        }
        let model = models[pick].clone();
        let busy = t.busy.is_some();
        let have = t.loaded.as_ref().is_some_and(|(m, ..)| m.id == model.id);
        // Already downloaded, here or on the account: load it without a click.
        let owned = t.list == Some(List::Downloaded) || t3k::is_cached(&model);
        if !have && !busy && owned && t.auto != Some(model.id) {
            t.auto = Some(model.id);
            if let Some(l) = &t.link {
                let _ = l.tx.send(T3kCommand::Download(model.clone()));
            }
        }
        if !have
            && !owned
            && ui
                .add_enabled(!busy, egui::Button::new("Download"))
                .on_hover_text("Download the model and check it is NAM A2")
                .test_id("t3k.download")
                .clicked()
        {
            t.note = None;
            if let Some(l) = &t.link {
                let _ = l.tx.send(T3kCommand::Download(model.clone()));
            }
        }
        let Some((m, path, parsed)) = &t.loaded else {
            return;
        };
        if m.id != model.id {
            return;
        }
        match parsed {
            Err(e) => {
                ui.label(egui::RichText::new(e).color(CORAL))
                    .test_id("t3k.invalid");
            }
            Ok(nm) => {
                ui.label(format!(
                    "\"{}\" by {}: NAM A2, loudness {:.1}, gain {:.2}",
                    nm.name(),
                    if nm.text[1].is_empty() {
                        "?"
                    } else {
                        &nm.text[1]
                    },
                    nm.levels[0],
                    nm.levels[1]
                ))
                .test_id("t3k.loaded");
                ui.horizontal(|ui| {
                    if ui
                        .button("Save .syx")
                        .on_hover_text("Write the model as a SysEx file for the NAM Scratch Pad")
                        .test_id("t3k.save_syx")
                        .clicked()
                    {
                        t.note = Some(match save_syx(nm, path) {
                            Ok(p) => (false, format!("Saved {}", p.display())),
                            Err(e) => (true, format!("Could not save: {e}")),
                        });
                    }
                    let can = st.can_write() && !st.nam_sending;
                    let why = if st.nam_sending {
                        "A model is being sent"
                    } else {
                        "Needs a connected unit"
                    };
                    if ui
                        .add_enabled(can, egui::Button::new("Audition (Scratch Pad)"))
                        .on_hover_text(
                            "Send the model to the volatile NAM Scratch Pad; no stored slot \
                             changes. Each audition replaces the previous one.",
                        )
                        .on_disabled_hover_text(why)
                        .test_id("t3k.audition")
                        .clicked()
                    {
                        t.confirm = None;
                        send(st, dev, nm, nam::Target::ScratchPad);
                    }
                    ui.separator();
                    t.slot = t.slot.max(1);
                    ui.add(egui::DragValue::new(&mut t.slot).range(1..=NAM_SLOTS))
                        .on_hover_text("NAM slot to install to, as the unit numbers them")
                        .test_id("t3k.slot");
                    if ui
                        .add_enabled(can, egui::Button::new("Install to slot"))
                        .on_hover_text("Store the model in this NAM slot on the unit")
                        .on_disabled_hover_text(why)
                        .test_id("t3k.install")
                        .clicked()
                    {
                        t.confirm = Some((t.slot - 1, nm.name().to_string()));
                    }
                });
                if let Some((n, name)) = t.confirm.clone() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "Write \"{name}\" to NAM slot {}? Whatever that slot holds \
                                 is overwritten.",
                                n + 1
                            ))
                            .color(AMBER),
                        );
                        if ui.button("Install").test_id("t3k.install.yes").clicked() {
                            send(st, dev, nm, nam::Target::Slot(n));
                            t.confirm = None;
                        }
                        if ui.button("Cancel").test_id("t3k.install.no").clicked() {
                            t.confirm = None;
                        }
                    });
                }
                sent_status(ui, st);
            }
        }
    });
}

/// NAM slots offered for installs.
/// ponytail: the unit's slot count is a runtime field in Axe-Edit (not found statically);
/// read it from the unit once its NAM slot query (fn 0x1C) is decoded.
const NAM_SLOTS: u16 = 128;

fn send(st: &mut AppState, dev: &Sender<Command>, m: &nam::NamModel, to: nam::Target) {
    let frames = nam::transfer(&nam::image(m), to, axe3::MODEL);
    if dev.send(Command::SendNam(frames)).is_ok() {
        st.nam_sending = true;
        st.nam_sent = None;
    }
}

/// The last transfer: sending, or what the unit answered.
fn sent_status(ui: &mut egui::Ui, st: &AppState) {
    if st.nam_sending {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Sending the model to the unit...");
        });
        return;
    }
    let text = match &st.nam_sent {
        None => return,
        Some(Err(())) => "The transfer stopped; see the status bar.".to_string(),
        Some(Ok(r)) if r.is_empty() => "Sent. The unit answered nothing.".to_string(),
        Some(Ok(r)) => format!(
            "Sent. The unit answered {} frame(s), first: {}",
            r.len(),
            r[0].get(..80).unwrap_or(&r[0])
        ),
    };
    ui.label(text).test_id("t3k.sent");
}

/// The model as a `.syx` next to its download, addressed to the NAM Scratch Pad so that
/// sending the file can never overwrite a stored slot.
fn save_syx(m: &nam::NamModel, nam_path: &std::path::Path) -> std::io::Result<PathBuf> {
    let frames = nam::transfer(&nam::image(m), nam::Target::ScratchPad, axe3::MODEL);
    let out = nam_path.with_extension("syx");
    std::fs::write(&out, frames.concat())?;
    Ok(out)
}
