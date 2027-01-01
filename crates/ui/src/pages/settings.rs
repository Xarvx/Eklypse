//! Ajustes. Casi todo pertenece al perfil en uso.

use egui::{Event, Id, Key, Popup, Rect, ScrollArea, Ui, UiBuilder, pos2, vec2};
use eklypse_core::clip::{duration, size};
use eklypse_core::i18n::{Lang, T};
use eklypse_core::paths::Paths;
use eklypse_core::profile::{
    AppSound, Audio, Board, Buffer, Capture, Codec, ColorSource, Controls, Corner, Method, Profile,
    Quality, Resolution, Spare, Timing,
};
use eklypse_core::protocol::Request;
use eklypse_core::settings::{Keep, Language};
use eklypse_core::theme::{Base, PRESETS};
use eklypse_core::{Hotkey, Rgb};

use crate::app::{App, Page};
use crate::icons::Icon;
use crate::preview::Preview;
use crate::skin::{Skin, body, color, mix, strong};
use crate::sounds::{Activity, Program, Test, Verdict};
use crate::widgets::{
    self, Tone, button, choice, entry, icon_button, pick, row, slider, swatch, text, toggle,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Capture,
    Sound,
    Controls,
    Keys,
    Alerts,
    Look,
    Motion,
    Storage,
    General,
}

impl Tab {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "settings" | "capture" => Self::Capture,
            "sound" => Self::Sound,
            "controls" => Self::Controls,
            "keys" => Self::Keys,
            "alerts" => Self::Alerts,
            "look" => Self::Look,
            "motion" => Self::Motion,
            "storage" => Self::Storage,
            "general" => Self::General,
            _ => return None,
        })
    }
}

const TABS: [(Tab, T); 9] = [
    (Tab::Capture, T::TabCapture),
    (Tab::Sound, T::TabSound),
    (Tab::Controls, T::TabControls),
    (Tab::Keys, T::TabKeys),
    (Tab::Alerts, T::TabAlerts),
    (Tab::Look, T::TabLook),
    (Tab::Motion, T::TabMotion),
    (Tab::Storage, T::TabStorage),
    (Tab::General, T::TabGeneral),
];

#[derive(Default)]
pub struct State {
    pub tab: Tab,
    /// Atajo que se está eligiendo.
    listening: Option<usize>,
    /// La combinación pulsada no sirve.
    unsafe_key: bool,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let skin = Skin::of(ui);
    let area = ui.max_rect();
    let list =
        Rect::from_min_max(area.min + vec2(-8.0, 18.0), pos2(area.left() + 170.0, area.bottom()));
    let mut side = ui.new_child(UiBuilder::new().id_salt("apartados").max_rect(list));
    side.spacing_mut().item_spacing.y = 2.0;
    for (tab, name) in TABS {
        if widgets::word(&mut side, name.s(), app.settings.tab == tab, 15.5).clicked() {
            stop_listening(app);
            app.settings.tab = tab;
        }
    }

    let place = Rect::from_min_max(pos2(area.left() + 210.0, area.top() + 8.0), area.max);
    let mut page = ui.new_child(UiBuilder::new().id_salt("ajustes").max_rect(place));
    page.spacing_mut().item_spacing.y = 0.0;
    let wide = page.available_width().min(712.0) - 12.0;
    if app.settings.tab != Tab::General {
        page.horizontal(|ui| {
            ui.set_height(34.0);
            let line = T::SettingsOfProfile.with(&[&app.profile().name]);
            text(ui, &line, body(13.5), skin.dim);
            if app.model.profiles.len() > 1
                && button(ui, T::SettingsOther.s(), Tone::Quiet).clicked()
            {
                app.go(&ui.ctx().clone(), Page::Profiles);
            }
        });
    }
    if app.settings.tab == Tab::Controls {
        // Se queda a la vista: abajo se cambia lo que se ve aquí.
        let place = Rect::from_min_size(page.cursor().min, vec2(wide, Preview::HEIGHT));
        let mut stage = page.new_child(UiBuilder::new().id_salt("esquina").max_rect(place));
        let profile = app.profile().clone();
        let last = app.model.settings.last_colors;
        let accent = profile.look.colors(app.tint(), last, app.system_accent).accent;
        app.preview.show(&mut stage, &profile.controls, accent);
        page.add_space(Preview::HEIGHT + 6.0);
    }
    let salt = app.settings.tab as u8;
    ScrollArea::vertical().id_salt(salt).auto_shrink(false).show(&mut page, |ui| {
        ui.set_max_width(wide);
        ui.spacing_mut().item_spacing.y = 0.0;
        let before = app.profile().clone();
        let mut profile = before.clone();
        match app.settings.tab {
            Tab::Capture => capture(app, ui, &mut profile),
            Tab::Sound => sound(app, ui, &mut profile),
            Tab::Controls => controls(app, ui, &mut profile.controls),
            Tab::Keys => keys(app, ui, &mut profile),
            Tab::Alerts => alerts(app, ui, &mut profile),
            Tab::Look => look(ui, &mut profile),
            Tab::Motion => motion(app, ui, &mut profile),
            Tab::Storage => storage(app, ui, &mut profile),
            Tab::General => general(app, ui),
        }
        ui.add_space(40.0);
        if profile != before {
            app.put_profile(&ui.ctx().clone(), profile);
        }
    });
}

fn capture(app: &App, ui: &mut Ui, profile: &mut Profile) {
    let c = &mut profile.capture;
    row(ui, T::CapLength.s(), T::CapLengthHint.s(), |ui| {
        // Escala por tramos: precisión en lo corto y alcance en lo largo.
        const STEPS: [u32; 20] = [
            5, 10, 15, 20, 25, 30, 40, 45, 60, 75, 90, 105, 120, 150, 180, 240, 300, 360, 480, 600,
        ];
        let near = STEPS.iter().enumerate().min_by_key(|(_, s)| s.abs_diff(c.seconds));
        let mut place = near.map_or(0, |n| n.0) as f32;
        let last = (STEPS.len() - 1) as f32;
        if slider(ui, &mut place, 0.0..=last, 1.0, |v| duration(STEPS[v as usize] as f32)) {
            c.seconds = STEPS[place as usize];
        }
    });
    row(ui, T::CapAuto.s(), T::CapAutoHint.s(), |ui| toggle(ui, &mut c.automatic));
    row(ui, T::CapQuality.s(), T::CapQualityHint.s(), |ui| {
        let options = [
            (Quality::Light, T::QualityLight.s()),
            (Quality::Balanced, T::QualityBalanced.s()),
            (Quality::High, T::QualityHigh.s()),
            (Quality::Custom, T::QualityCustom.s()),
        ];
        choice(ui, &mut c.quality, &options);
    });
    if c.quality == Quality::Custom {
        row(ui, T::CapBitrate.s(), "", |ui| {
            let mut rate = c.custom_mbps as f32;
            if slider(ui, &mut rate, 2.0..=80.0, 1.0, |v| format!("{v:.0} Mb/s")) {
                c.custom_mbps = rate as u32;
            }
        });
    }
    row(ui, T::CapSize.s(), T::CapSizeHint.s(), |ui| {
        let options = [
            (Resolution::Source, T::SizeSource.s()),
            (Resolution::P1440, "1440p"),
            (Resolution::P1080, "1080p"),
            (Resolution::P720, "720p"),
        ];
        choice(ui, &mut c.resolution, &options);
    });
    row(ui, T::CapFps.s(), "", |ui| {
        choice(ui, &mut c.fps, &Capture::FPS.map(|f| (f, fps_name(f))));
    });

    let (w, h) = app.model.status.video.as_ref().map_or_else(
        || {
            let monitor = ui.ctx().input(|i| i.viewport().monitor_size);
            let screen = monitor.unwrap_or(vec2(1920.0, 1080.0)) * ui.ctx().pixels_per_point();
            c.resolution.fit(screen.x.round() as u32, screen.y.round() as u32)
        },
        |v| (v.width, v.height),
    );
    let bytes = c.buffer_bytes(w, h, profile.controls.videos(), profile.audio.total_kbps());
    let c = &mut profile.capture;
    let place = if c.uses_disk(bytes) { T::CapCostDisk } else { T::CapCostMemory };
    let cost = place.with(&[&size(bytes, Lang::current()), &w, &h]);
    row(ui, T::CapBuffer.s(), &cost, |ui| {
        let options = [
            (Buffer::Auto, T::Auto.s()),
            (Buffer::Memory, T::BufferMemory.s()),
            (Buffer::Disk, T::BufferDisk.s()),
        ];
        choice(ui, &mut c.buffer, &options);
    });

    row(ui, T::CapBehind.s(), T::CapBehindHint.s(), |ui| toggle(ui, &mut c.behind));

    widgets::heading(ui, T::Advanced.s());
    row(ui, T::CapCodec.s(), T::CapCodecHint.s(), |ui| {
        choice(ui, &mut c.codec, &[(Codec::H264, "H.264"), (Codec::Hevc, "HEVC")]);
    });
    row(ui, T::CapTiming.s(), T::CapTimingHint.s(), |ui| {
        let options =
            [(Timing::Constant, T::TimingFixed.s()), (Timing::Variable, T::TimingSaving.s())];
        choice(ui, &mut c.timing, &options);
    });
    row(ui, T::CapMethod.s(), T::CapMethodHint.s(), |ui| {
        let options = [
            (Method::Auto, T::Auto.s()),
            (Method::Screen, T::MethodScreen.s()),
            (Method::Window, T::MethodWindow.s()),
        ];
        choice(ui, &mut c.method, &options);
    });
    row(ui, T::CapCursor.s(), "", |ui| toggle(ui, &mut c.cursor));
}

fn fps_name(fps: u32) -> &'static str {
    match fps {
        30 => "30",
        60 => "60",
        90 => "90",
        _ => "120",
    }
}

fn sound(app: &mut App, ui: &mut Ui, profile: &mut Profile) {
    app.sounds.watch(ui.ctx(), app.model.status.pid);
    let a = &mut profile.audio;
    let dim = Skin::of(ui).dim;
    widgets::heading(ui, T::SoundList.s());
    text(ui, T::SoundListHint.s(), body(13.5), dim);
    ui.add_space(6.0);
    sources(app, ui, a);

    widgets::heading(ui, T::SoundVoice.s());
    voice(app, ui, a);

    widgets::heading(ui, T::SoundFile.s());
    row(ui, T::SoundSplit.s(), T::SoundSplitHint.s(), |ui| toggle(ui, &mut a.separate));
    row(ui, T::SoundQuality.s(), "", |ui| {
        let options = [(96, "96"), (128, "128"), (160, "160"), (192, "192 kb/s")];
        choice(ui, &mut a.kbps, &options);
    });
}

/// Un interruptor con su volumen al lado, que solo sirve encendido.
fn switch(ui: &mut Ui, on: &mut bool, volume: &mut f32) {
    toggle(ui, on);
    if *on {
        slider(ui, volume, 0.0..=2.0, 0.05, widgets::percent);
    }
}

/// Todo lo que se puede oír del equipo, cada cosa con su interruptor y su volumen.
fn sources(app: &App, ui: &mut Ui, a: &mut Audio) {
    // Grabando el escritorio no hay un juego aparte: es el equipo entero.
    let desktop = app.model.status.desktop;
    let (first, hint) = if desktop {
        (T::SoundComputer.s(), T::SoundComputerHint.s())
    } else {
        (T::SoundGame.s(), "")
    };
    row(ui, first, hint, |ui| switch(ui, &mut a.game, &mut a.game_volume));

    let programs = app.sounds.programs();
    let mut gone = None;
    for (i, sound) in a.apps.iter_mut().enumerate() {
        let activity = programs.iter().find(|p| p.exe == sound.exe).map(|p| p.activity);
        let detail = match activity {
            Some(Activity::Playing) => T::SoundPlaying,
            Some(_) => T::SoundOpen,
            None if sound.on => T::SoundClosedOn,
            None => T::SoundClosed,
        };
        let AppSound { exe, name, on, volume } = sound;
        ui.push_id(&*exe, |ui| {
            row(ui, name, detail.s(), |ui| {
                switch(ui, on, volume);
                if !*on
                    && activity < Some(Activity::Quiet)
                    && icon_button(ui, Icon::Close, T::SoundForget.s()).clicked()
                {
                    gone = Some(i);
                }
            });
        });
    }
    if let Some(i) = gone {
        a.apps.remove(i);
    }

    // Los que tienen algo que sonar se ofrecen sin que haya que buscarlos. Mientras no
    // se toquen, van con todo lo demás.
    let others: Vec<&Program> =
        programs.iter().filter(|p| !a.apps.iter().any(|s| s.exe == p.exe)).collect();
    for program in others.iter().filter(|p| p.activity > Activity::Open) {
        let playing = program.activity == Activity::Playing;
        let detail = if playing { T::SoundPlaying } else { T::SoundOpen };
        let mut sound = AppSound::new(&program.exe, &program.name);
        let now = a.now(desktop);
        (sound.on, sound.volume) = (now.others, now.others_volume);
        let before = sound.clone();
        ui.push_id(&program.exe, |ui| {
            row(ui, &program.name, detail.s(), |ui| switch(ui, &mut sound.on, &mut sound.volume));
        });
        if sound != before {
            a.apps.push(sound);
        }
    }
    if !desktop {
        row(ui, T::SoundOthers.s(), T::SoundOthersHint.s(), |ui| {
            switch(ui, &mut a.others, &mut a.others_volume);
        });
    }

    row(ui, T::SoundMissing.s(), T::SoundMissingHint.s(), |ui| {
        let skin = Skin::of(ui);
        let add = button(ui, T::SoundAdd.s(), Tone::Plain);
        Popup::menu(&add).width(250.0).frame(widgets::menu_frame(&skin)).show(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for program in others.iter().filter(|p| p.activity == Activity::Open) {
                    if entry(ui, &program.name, false).clicked() {
                        a.apps.push(AppSound::new(&program.exe, &program.name));
                        ui.close();
                    }
                }
            });
            ui.separator();
            if entry(ui, T::SoundBrowse.s(), false).clicked() {
                ui.close();
                browse(a);
            }
        });
    });
}

/// Elige a mano el ejecutable de un programa.
fn browse(a: &mut Audio) {
    let mut dialog = rfd::FileDialog::new().set_title(T::HomeHeardAdd.s());
    if cfg!(windows) {
        dialog = dialog.add_filter(T::Programs.s(), &["exe"]);
    }
    let Some(path) = dialog.pick_file() else { return };
    a.set_app(&path.to_string_lossy(), &eklypse_games::program_name(&path), true);
}

fn voice(app: &mut App, ui: &mut Ui, a: &mut Audio) {
    row(ui, T::SoundMic.s(), T::SoundMicHint.s(), |ui| toggle(ui, &mut a.mic));
    if !a.mic {
        app.sounds.test = None;
        return;
    }
    let list = app.sounds.microphones();
    let used = list.iter().find(|m| a.mic_device.is_empty() || m.id == a.mic_device);
    let hint = match used {
        Some(m) if m.wireless => T::SoundMicWireless.s().to_owned(),
        Some(m) if a.mic_device.is_empty() => T::SoundMicNow.with(&[&m.name]),
        _ => String::new(),
    };
    let options: Vec<(String, String)> =
        std::iter::once((String::new(), T::SoundMicDefault.s().to_owned()))
            .chain(list.iter().map(|m| (m.id.clone(), m.name.clone())))
            .collect();
    let shown = match options.iter().find(|o| o.0 == a.mic_device) {
        Some(option) => &option.1,
        // Todavía no se sabe cuáles hay.
        None if list.is_empty() => "…",
        None => T::SoundMicMissing.s(),
    };
    row(ui, T::SoundMicDevice.s(), &hint, |ui| {
        if let Some(device) = pick(ui, shown, &a.mic_device, &options) {
            a.mic_device = device;
        }
    });
    row(ui, T::SoundVolume.s(), "", |ui| {
        slider(ui, &mut a.mic_volume, 0.0..=Audio::MAX_MIC, 0.05, widgets::percent);
    });

    let ctx = ui.ctx().clone();
    let verdict = app.sounds.listen(&ctx, a);
    if app.sounds.failed() {
        app.say(T::SoundTryFailed.s(), T::SoundTryFailedHint.s());
    }
    let detail = match verdict {
        None => T::SoundTryHint,
        Some(Verdict::Waiting) => T::SoundTrySpeak,
        Some(Verdict::Nothing) => T::SoundTryNothing,
        Some(Verdict::Low) => T::SoundTryLow,
        Some(Verdict::Good) => T::SoundTryGood,
    };
    row(ui, T::SoundTry.s(), detail.s(), |ui| {
        let Some(level) = app.sounds.test.as_ref().map(|t| t.level) else {
            if button(ui, T::SoundTryStart.s(), Tone::Plain).clicked() {
                app.sounds.start_test(&ctx, &a.mic_device);
            }
            return;
        };
        if button(ui, T::SoundTryStop.s(), Tone::Plain).clicked() {
            app.sounds.test = None;
        }
        let part = |db: f32| 1.0 - db / Test::FLOOR;
        widgets::meter(ui, part(level), part(Test::GOOD));
    });
}

fn controls(app: &App, ui: &mut Ui, c: &mut Controls) {
    row(ui, T::CtrlShow.s(), T::CtrlShowHint.s(), |ui| toggle(ui, &mut c.show));
    if !c.show {
        return;
    }
    row(ui, T::CtrlBoth.s(), T::CtrlBothHint.s(), |ui| toggle(ui, &mut c.both));
    row(ui, T::CtrlBoard.s(), T::CtrlBoardHint.s(), |ui| {
        let options = [
            (Board::None, T::No.s()),
            (Board::Small, T::BoardSmall.s()),
            (Board::Half, T::BoardHalf.s()),
            (Board::Arrows, T::BoardArrows.s()),
        ];
        choice(ui, &mut c.board, &options);
    });
    row(ui, T::CtrlMouse.s(), T::CtrlMouseHint.s(), |ui| toggle(ui, &mut c.mouse));
    let found = c.pad && app.preview.connected;
    let hint = if found { T::CtrlPadFound } else { T::CtrlPadHint };
    row(ui, T::CtrlPad.s(), hint.s(), |ui| toggle(ui, &mut c.pad));
    row(ui, T::Corner.s(), "", |ui| corner(ui, &mut c.corner));
    row(ui, T::CapSize.s(), "", |ui| {
        slider(ui, &mut c.scale, Controls::SCALE, 0.05, widgets::percent);
    });
    let dim = Skin::of(ui).dim;
    ui.add_space(14.0);
    if app.model.status.desktop {
        text(ui, T::CtrlDesktop.s(), body(13.5), dim);
        ui.add_space(6.0);
    }
    text(ui, T::CtrlTyping.s(), body(13.5), dim);
}

fn corner(ui: &mut Ui, chosen: &mut Corner) {
    let options = [
        (Corner::TopLeft, T::CornerTopLeft.s()),
        (Corner::TopRight, T::CornerTopRight.s()),
        (Corner::BottomLeft, T::CornerBottomLeft.s()),
        (Corner::BottomRight, T::CornerBottomRight.s()),
    ];
    let names = options.map(|(c, n)| (c, n.to_owned()));
    let shown = names.iter().find(|o| o.0 == *chosen).map_or("", |o| &o.1);
    if let Some(corner) = pick(ui, shown, chosen, &names) {
        *chosen = corner;
    }
}

fn stop_listening(app: &mut App) {
    if app.settings.listening.take().is_some() {
        app.settings.unsafe_key = false;
        app.send(Request::SuspendHotkeys(false));
    }
}

fn keys(app: &mut App, ui: &mut Ui, profile: &mut Profile) {
    let rows = [
        (T::TraySave, T::KeySaveHint),
        (T::KeyRecord, T::KeyRecordHint),
        (T::KeyPause, T::KeyPauseHint),
        (T::TrayOpen, T::KeyOpenHint),
        (T::ShotTake, T::ShotHint),
    ];
    if app.settings.listening.is_some() {
        match pressed(ui) {
            Some(Heard::Cancel) => stop_listening(app),
            Some(Heard::Keys(key)) if !key.is_safe() => app.settings.unsafe_key = true,
            Some(Heard::Keys(key)) => {
                let chosen = app.settings.listening;
                // Una combinación solo puede hacer una cosa.
                for (i, slot) in slots(profile).into_iter().enumerate() {
                    if Some(i) == chosen {
                        *slot = Some(key);
                    } else if *slot == Some(key) {
                        *slot = None;
                    }
                }
                stop_listening(app);
            }
            None => {}
        }
    }
    for (i, (name, hint)) in rows.into_iter().enumerate() {
        let current = *slots(profile)[i];
        let listening = app.settings.listening == Some(i);
        let hint = if listening && app.settings.unsafe_key { T::KeyUnsafe } else { hint };
        row(ui, name.s(), hint.s(), |ui| {
            let shown = match current {
                _ if listening => T::KeyPress.s().to_owned(),
                Some(key) => key.to_string(),
                None => T::KeyNone.s().into(),
            };
            let tone = if listening { Tone::Main } else { Tone::Plain };
            if button(ui, &shown, tone).clicked() {
                if listening {
                    stop_listening(app);
                } else {
                    app.settings.listening = Some(i);
                    app.settings.unsafe_key = false;
                    app.send(Request::SuspendHotkeys(true));
                }
            }
            if current.is_some() && !listening && button(ui, T::KeyClear.s(), Tone::Quiet).clicked()
            {
                *slots(profile)[i] = None;
            }
        });
    }
    row(ui, T::ShotAnywhere.s(), T::ShotAnywhereHint.s(), |ui| {
        toggle(ui, &mut profile.shots.anywhere)
    });
}

fn slots(profile: &mut Profile) -> [&mut Option<Hotkey>; 5] {
    let h = &mut profile.hotkeys;
    [&mut h.save, &mut h.record, &mut h.pause, &mut h.open, &mut h.shot]
}

enum Heard {
    Keys(Hotkey),
    Cancel,
}

fn pressed(ui: &Ui) -> Option<Heard> {
    ui.ctx().input_mut(|input| {
        let heard = input.events.iter().find_map(|event| match event {
            Event::Key { key: Key::Escape, pressed: true, .. } => Some(Heard::Cancel),
            Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } => {
                let key = physical_key.unwrap_or(*key);
                let name = match key {
                    Key::ArrowUp => "Up",
                    Key::ArrowDown => "Down",
                    Key::ArrowLeft => "Left",
                    Key::ArrowRight => "Right",
                    other => other.name(),
                };
                Hotkey::new(modifiers.ctrl, modifiers.alt, modifiers.shift, name).map(Heard::Keys)
            }
            _ => None,
        });
        // Que ningún control reaccione a las teclas que se están eligiendo.
        input.events.retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_)));
        heard
    })
}

fn alerts(app: &App, ui: &mut Ui, profile: &mut Profile) {
    let a = &mut profile.alerts;
    row(ui, T::AlertOverlay.s(), T::AlertOverlayHint.s(), |ui| toggle(ui, &mut a.overlay));
    if a.overlay {
        row(ui, T::Corner.s(), "", |ui| corner(ui, &mut a.corner));
    }
    row(ui, T::AlertSound.s(), T::AlertSoundHint.s(), |ui| toggle(ui, &mut a.sound));
    if a.sound {
        row(ui, T::AlertVolume.s(), "", |ui| {
            slider(ui, &mut a.volume, 0.0..=1.0, 0.05, widgets::percent);
        });
    }
    ui.add_space(16.0);
    if button(ui, T::AlertTry.s(), Tone::Plain).clicked() {
        app.send(Request::PreviewAlert);
    }
}

fn look(ui: &mut Ui, profile: &mut Profile) {
    let skin = Skin::of(ui);
    let l = &mut profile.look;
    let hint = match l.color {
        ColorSource::Cover => T::LookCoverHint,
        ColorSource::Fixed => T::LookFixedHint,
        ColorSource::System => T::LookSystemHint,
    };
    row(ui, T::LookColor.s(), hint.s(), |ui| {
        let options = [
            (ColorSource::Cover, T::LookCover.s()),
            (ColorSource::Fixed, T::LookFixed.s()),
            (ColorSource::System, T::LookSystem.s()),
        ];
        choice(ui, &mut l.color, &options);
    });
    if l.color == ColorSource::Cover {
        row(ui, T::LookSpare.s(), T::LookSpareHint.s(), |ui| {
            let options = [
                (Spare::Eclipse, T::LookSpareEclipse.s()),
                (Spare::Last, T::LookSpareLast.s()),
                (Spare::Own, T::LookSpareOwn.s()),
            ];
            choice(ui, &mut l.spare, &options);
        });
    }
    if l.color == ColorSource::Fixed || (l.color == ColorSource::Cover && l.spare == Spare::Own) {
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            for preset in &PRESETS {
                let chosen = (preset.ground, preset.accent) == (l.ground, l.accent);
                if sample(ui, &skin, preset.ground, preset.accent, preset.name, chosen) {
                    (l.ground, l.accent) = (preset.ground, preset.accent);
                }
            }
        });
        ui.add_space(8.0);
        row(ui, T::LookGround.s(), "", |ui| swatch(ui, &mut l.ground));
        row(ui, T::LookAccent.s(), "", |ui| swatch(ui, &mut l.accent));
    }
    row(ui, T::LookBase.s(), T::LookBaseHint.s(), |ui| {
        let options = [
            (Base::Dusk, T::BaseDusk.s()),
            (Base::Black, T::BaseBlack.s()),
            (Base::Day, T::BaseDay.s()),
        ];
        choice(ui, &mut l.base, &options);
    });
    row(ui, T::LookTint.s(), T::LookTintHint.s(), |ui| {
        slider(ui, &mut l.tint, 0.0..=1.0, 0.05, widgets::percent);
    });
    row(ui, T::LookScale.s(), "", |ui| {
        slider(ui, &mut l.scale, 0.8..=1.5, 0.05, widgets::percent);
    });
}

/// Una pareja de colores tal y como quedaría puesta.
fn sample(ui: &mut Ui, skin: &Skin, ground: Rgb, accent: Rgb, name: &str, chosen: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(124.0, 62.0), egui::Sense::click());
    let near = ui.ctx().animate_bool_with_time(response.id, response.hovered(), skin.quick);
    let painter = ui.painter();
    painter.rect_filled(rect, 4, color(ground));
    painter.circle_filled(rect.left_top() + vec2(20.0, 20.0), 8.0, color(accent));
    painter.circle_filled(rect.left_top() + vec2(20.0, 20.0), 6.2, egui::Color32::BLACK);
    let ink = color(eklypse_core::theme::on_color(ground));
    let at = rect.left_bottom() + vec2(12.0, -9.0);
    painter.text(at, egui::Align2::LEFT_BOTTOM, name, strong(13.5), ink);
    let edge = if chosen { skin.accent } else { mix(skin.line, skin.dim, near) };
    let stroke = egui::Stroke::new(if chosen { 2.0 } else { 1.0 }, edge);
    painter.rect_stroke(rect, 4, stroke, egui::StrokeKind::Outside);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn motion(app: &App, ui: &mut Ui, profile: &mut Profile) {
    let skin = Skin::of(ui);
    let m = &mut profile.motion;
    row(ui, T::MotionOn.s(), T::MotionOnHint.s(), |ui| toggle(ui, &mut m.enabled));
    ui.add_enabled_ui(m.enabled, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        row(ui, T::MotionInterface.s(), T::MotionInterfaceHint.s(), |ui| {
            toggle(ui, &mut m.interface)
        });
        row(ui, T::MotionEclipse.s(), T::MotionEclipseHint.s(), |ui| toggle(ui, &mut m.eclipse));
        row(ui, T::MotionColor.s(), T::MotionColorHint.s(), |ui| toggle(ui, &mut m.color));
        row(ui, T::MotionSpeed.s(), "", |ui| {
            slider(ui, &mut m.speed, 0.5..=2.0, 0.25, |v| {
                format!("{} ×", eklypse_core::clip::decimal(f64::from(v), 2, Lang::current()))
            });
        });
        row(ui, T::MotionSystem.s(), T::MotionSystemHint.s(), |ui| {
            toggle(ui, &mut m.follow_system)
        });
    });
    if m.enabled && m.follow_system && !app.air.system {
        ui.add_space(12.0);
        text(ui, T::MotionSystemOff.s(), body(14.0), skin.accent);
    }
}

fn storage(app: &mut App, ui: &mut Ui, profile: &mut Profile) {
    let s = &mut profile.storage;
    let folder = s.folder.clone().unwrap_or_else(Paths::default_clips);
    row(ui, T::StoreFolder.s(), &folder.display().to_string(), |ui| {
        if button(ui, T::StoreChoose.s(), Tone::Plain).clicked()
            && let Some(picked) = rfd::FileDialog::new().set_title(T::StoreFolder.s()).pick_folder()
        {
            s.folder = Some(picked);
        }
        if s.folder.is_some() && button(ui, T::StoreReset.s(), Tone::Quiet).clicked() {
            s.folder = None;
        }
    });
    row(ui, T::StoreByGame.s(), T::StoreByGameHint.s(), |ui| toggle(ui, &mut s.by_game));
    let example = eklypse_core::clip::file_stem(
        &s.template,
        T::StoreExampleGame.s(),
        &profile.name,
        chrono::Local::now(),
    );
    let s = &mut profile.storage;
    row(ui, T::StoreName.s(), &format!("{example}.mp4"), |ui| {
        let mut template = s.template.clone();
        let id = Id::unique("plantilla");
        if widgets::field(ui, id, &mut template, 300.0, "{game} {date} {time}").changed() {
            s.template = template;
        }
    });
    ui.add_space(10.0);
    let color = Skin::of(ui).dim;
    text(ui, T::StoreNameHint.s(), body(13.0), color);

    widgets::heading(ui, T::StoreMore.s());
    text(ui, T::StoreMoreHint.s(), body(13.5), color);
    ui.add_space(6.0);
    let mut gone = None;
    for (i, folder) in app.model.settings.more_folders.iter().enumerate() {
        let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy();
        ui.push_id(i, |ui| {
            row(ui, &name, &folder.display().to_string(), |ui| {
                if button(ui, T::StoreMoreRemove.s(), Tone::Quiet).clicked() {
                    gone = Some(i);
                }
            });
        });
    }
    if let Some(i) = gone {
        let mut settings = app.model.settings.clone();
        settings.more_folders.remove(i);
        app.put_settings(settings);
        app.watch_folders();
    }
    ui.add_space(10.0);
    if button(ui, T::StoreMoreAdd.s(), Tone::Plain).clicked() {
        app.add_folder();
    }
}

fn general(app: &mut App, ui: &mut Ui) {
    ui.add_space(10.0);
    let before = app.model.settings.clone();
    let mut s = before.clone();
    row(ui, T::GenLanguage.s(), "", |ui| {
        let options = [
            (Language::Auto, T::GenLanguageAuto.s()),
            (Language::Es, "Español"),
            (Language::En, "English"),
        ];
        choice(ui, &mut s.language, &options);
    });
    row(ui, T::GenDesktop.s(), T::GenDesktopHint.s(), |ui| {
        let options = [(false, T::HomeSeenGame.s()), (true, T::HomeSeenDesktop.s())];
        choice(ui, &mut s.desktop, &options);
    });
    row(ui, T::GenAutostart.s(), T::GenAutostartHint.s(), |ui| toggle(ui, &mut s.autostart));
    row(ui, T::GenCovers.s(), T::GenCoversHint.s(), |ui| toggle(ui, &mut s.online_covers));
    row(ui, T::GenRecover.s(), T::GenRecoverHint.s(), |ui| toggle(ui, &mut s.recover));
    if s.recover {
        row(ui, T::GenRecoverFor.s(), "", |ui| {
            let options = [
                (Keep::Restart, T::KeepRestart.s()),
                (Keep::Day, T::KeepDay.s()),
                (Keep::Week, T::KeepWeek.s()),
                (Keep::Month, T::KeepMonth.s()),
            ];
            choice(ui, &mut s.recover_for, &options);
        });
    }
    row(ui, T::GenUpdates.s(), T::GenUpdatesHint.s(), |ui| {
        toggle(ui, &mut s.updates);
        if button(ui, T::GenUpdateNow.s(), Tone::Plain).clicked() {
            app.updater.look(&ui.ctx().clone(), true);
        }
    });
    row(ui, T::GenNews.s(), eklypse_core::news::VERSION, |ui| {
        if button(ui, T::GenNewsOpen.s(), Tone::Plain).clicked() {
            app.news = true;
            app.go(&ui.ctx().clone(), Page::Home);
        }
    });
    row(ui, T::GenTips.s(), T::GenTipsHint.s(), |ui| toggle(ui, &mut s.tips));
    row(ui, T::GenFiles.s(), T::GenFilesHint.s(), |ui| {
        if button(ui, T::GenFilesOpen.s(), Tone::Plain).clicked() {
            crate::sys::open(&app.paths.config);
        }
    });
    row(ui, T::GenLog.s(), T::GenLogHint.s(), |ui| {
        if button(ui, T::GenLogOpen.s(), Tone::Plain).clicked() {
            crate::sys::open(&app.paths.log());
        }
    });
    row(ui, T::GenQuit.s(), T::GenQuitHint.s(), |ui| {
        if button(ui, T::TrayQuit.s(), Tone::Danger).clicked() {
            app.send(Request::Quit);
        }
    });
    ui.add_space(16.0);
    if button(ui, T::Credits.s(), Tone::Quiet).clicked() {
        app.go(&ui.ctx().clone(), Page::Credits);
    }
    if s != before {
        app.put_settings(s);
    }
}
