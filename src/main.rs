#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod audio;
#[cfg(target_os = "macos")]
mod macos;
mod noise;
mod terms;
mod persian;
fn terms_text() -> String {
    std::fs::read_to_string(config().with_file_name("terms.tsv"))
        .unwrap_or_else(|_| terms::DEFAULT.to_string())
}
mod dictate;
use dictate::Keys;
use iced::{Background, Border, Font};
mod shortcut;
#[cfg(target_os = "linux")]
fn notify(message: &str) {
    let message = message.to_string();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send")
            .args(["-t", "1500", "Nevisa", &message])
            .status();
    });
}
fn config() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".config/nevisa/shortcut")
}
fn key(name: &str) -> Option<Keys> {
    if name == "Off" {
        None
    } else {
        Keys::open(name).ok()
    }
}
use iced::{
    Color,
    Length::Fill,
    Subscription, Task, Theme,
    widget::{Space, button, column, container, row, scrollable, text, text_editor},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
fn main() -> iced::Result {
    let background = cfg!(target_os = "linux") && std::env::args().any(|s| s == "--background");
    #[cfg(target_os = "linux")]
    let socket = {
        use std::os::{
            linux::net::SocketAddrExt,
            unix::net::{SocketAddr, UnixDatagram},
        };
        let id = format!(
            "nevisa:{}:{}",
            std::env::var("XDG_RUNTIME_DIR").unwrap_or_default(),
            std::env::var("DISPLAY").unwrap_or_default()
        );
        let addr = SocketAddr::from_abstract_name(id).unwrap();
        match UnixDatagram::bind_addr(&addr) {
            Ok(s) => {
                s.set_nonblocking(true).unwrap();
                s
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                if !background {
                    let _ = UnixDatagram::unbound()
                        .unwrap()
                        .send_to_addr(b"show", &addr);
                }
                return Ok(());
            }
            Err(e) => panic!("Nevisa socket: {e}"),
        }
    };
    iced::application("نویسا • Nevisa", App::update, App::view)
        .theme(|_| Theme::Light)
        .font(include_bytes!("../assets/lucide.ttf").as_slice())
        .font(include_bytes!("../assets/Inter-Regular.ttf").as_slice())
        .font(include_bytes!("../assets/Inter-SemiBold.ttf").as_slice())
        .font(include_bytes!("../assets/Inter-Bold.ttf").as_slice())
        .default_font(Font::with_name("Inter"))
        .subscription(App::subscription)
        .window(iced::window::Settings {
            visible: !background,
            icon: iced::window::icon::from_rgba(
                include_bytes!("../assets/nevisa.rgba").to_vec(),
                64,
                64,
            )
            .ok(),
            size: iced::Size::new(1010., 720.),
            exit_on_close_request: !cfg!(any(target_os = "linux", target_os = "macos")),
            ..Default::default()
        })
        .run_with(move || {
            let saved = std::fs::read_to_string(config()).unwrap_or_default();
            let mut app = App::default();
            app.hidden = background;
            if let Ok(bytes) = std::fs::read(config().with_file_name("preview")) {
                for (slot, value) in app.preview.iter_mut().zip(bytes) { *slot = value % 3; }
            }
            app.glossary = terms::Terms::parse(&terms_text());
            app.clean = std::fs::read_to_string(config().with_file_name("noise"))
                .unwrap_or_default()
                != "off";
            app.tech = std::fs::read_to_string(config().with_file_name("tech")).unwrap_or_default()
                != "off";
            app.shortcut = if saved == "Off" || shortcut::valid(saved.trim()) { saved.trim().to_string() } else { "F8".into() };
            app.keys = key(&app.shortcut);
            app.english = std::fs::read_to_string(config().with_file_name("language"))
                .as_deref()
                .is_ok_and(|s| s == "en");
            #[cfg(target_os = "linux")]
            {
                app.socket = Some(socket);
            }
            (app, Task::none())
        })
}
#[test]
fn dictation_without_destination_still_reaches_history() {
    let mut app = App::default();
    app.testing = Some((std::time::Instant::now(), false));
    let _ = app.update(Msg::LeaveShortcutSettings);
    app.shortcut_event(Some(true));
    assert!(app.dictating && app.target.is_none());
    app.shortcut_event(Some(false));
    assert!(app.job.as_ref().unwrap().stop.load(Ordering::Relaxed));
    for _ in 0..100 {
        let _ = app.update(Msg::Tick);
        if app.job.is_none() { break; }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!app.dictating && app.pending.is_none());
    assert_eq!(app.history[0].1,"سلام دنیا امروز خوبه تمام");
}

#[cfg(target_os = "macos")]
#[test]
fn closing_window_keeps_global_recording_alive_until_release() {
    let mut app = App {
        mic: true,
        dictating: true,
        job: Some(Job {
            rx: mpsc::channel().1,
            stop: Arc::new(AtomicBool::new(false)),
        }),
        ..Default::default()
    };
    let _ = app.update(Msg::Hide(iced::window::Id::unique()));
    assert!(!app.job.as_ref().unwrap().stop.load(Ordering::Relaxed));
    app.shortcut_event(Some(false));
    assert!(app.job.as_ref().unwrap().stop.load(Ordering::Relaxed));
}

#[test]
fn shortcut_test_does_not_record() {
    let mut app = App {
        testing: Some((std::time::Instant::now(), false)),
        ..Default::default()
    };
    app.shortcut_event(Some(true));
    app.shortcut_event(Some(false));
    assert!(app.testing.is_none() && app.job.is_none() && !app.dictating);
}

struct Job {
    rx: mpsc::Receiver<String>,
    stop: Arc<AtomicBool>,
}
#[derive(Default)]
struct App {
    clean: bool,
    tech: bool,
    glossary: terms::Terms,
    dict: text_editor::Content,
    hidden: bool,
    #[cfg(target_os = "linux")]
    socket: Option<std::os::unix::net::UnixDatagram>,
    shortcut: String,
    capturing: bool,
    testing: Option<(std::time::Instant,bool)>,
    key_status: String,
    paste_since: Option<std::time::Instant>,
    keys: Option<Keys>,
    target: Option<u32>,
    dictating: bool,
    #[cfg(target_os = "macos")]
    indicator: macos::Indicator,
    pending: Option<String>,

    draft: String,
    committed: String,
    original: String,
    preview: [u8; 3],

    page: usize,
    collapsed: bool,
    history: Vec<(std::time::Instant, String, bool)>,
    selected: Option<usize>,
    mic: bool,
    level: f32,
    phase: usize,
    english: bool,
    body: text_editor::Content,
    status: String,
    job: Option<Job>,
}
#[derive(Debug, Clone)]
enum Msg {
    Switch(bool),
    Dict(text_editor::Action),
    SaveTerms,
    Learn,
    Preview(usize, u8),
    Hide(iced::window::Id),
    Quit,
    Shortcut(String),
    Capture,
    LeaveShortcutSettings,
    TestShortcut,
    KeyInput(iced::keyboard::key::Physical, iced::keyboard::Modifiers),
    Page(usize),
    Toggle,
    Select(usize),
    Duplicate(usize),
    Open,
    File(Option<PathBuf>),
    Mic,
    Stop,
    Tick,
    #[cfg(any(target_os="windows",target_os="macos"))]
    NativeKey((u32,bool)),
    Lang(&'static str),
    Edit(text_editor::Action),
    Copy,
    Save,
    Saved(String),
}
impl App {
    fn subscription(&self) -> Subscription<Msg> {
        Subscription::batch([
            iced::window::close_requests().map(Msg::Hide),
            if self.capturing || self.testing.is_some() {
                iced::event::listen_with(|event,_,_| match event {
                    iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { physical_key, modifiers,.. }) =>
                        Some(Msg::KeyInput(physical_key,modifiers)),
                    iced::Event::Window(iced::window::Event::Unfocused) => Some(Msg::LeaveShortcutSettings),
                    _ => None,
                })
            } else { Subscription::none() },
            #[cfg(any(target_os="windows",target_os="macos"))]
            Subscription::run(dictate::events).map(Msg::NativeKey),
            iced::time::every(Duration::from_millis(45)).map(|_| Msg::Tick),
        ])
    }
    fn update(&mut self, msg: Msg) -> Task<Msg> {
        if matches!(&msg,Msg::Page(_) | Msg::Hide(_)) {
            self.testing = None;
            self.capturing = false;
            self.key_status.clear();
        }
        match msg {
            Msg::LeaveShortcutSettings => {
                self.capturing = false;
                if self.testing.take().is_some() {
                    self.key_status = "Test ended • shortcut now controls dictation".into();
                }
            }
            Msg::Quit => return iced::exit(),
            Msg::Hide(id) => {
                if self.mic && !self.dictating {
                    if let Some(j) = &self.job {
                        j.stop.store(true, Ordering::Relaxed);
                    }
                }
                #[cfg(target_os = "macos")]
                return iced::window::minimize(id, true);
                #[cfg(not(target_os = "macos"))]
                {
                    self.hidden = true;
                    return iced::window::change_mode(id, iced::window::Mode::Hidden);
                }
            }
            Msg::Toggle => self.collapsed = !self.collapsed,
            Msg::Page(page) => {
                if page == 5 {
                    self.dict = text_editor::Content::with_text(&terms_text().replace("\t", " = "));
                }
                self.page = page;
            }
            Msg::Dict(a) => self.dict.perform(a),
            Msg::Preview(slot, value) => {
                self.preview[slot] = value;
                let path = config().with_file_name("preview");
                if std::fs::create_dir_all(path.parent().unwrap()).and_then(|_| std::fs::write(path, self.preview)).is_err() {
                    self.status = "Could not save preview preferences".into();
                }
            }
            Msg::Learn if self.job.is_none() => {
                if let Some((from,to)) = persian::correction(&self.original,&self.body.text()) {
                    let path = config().with_file_name("terms.tsv");
                    let existing = match std::fs::read_to_string(&path) {
                        Ok(data) => data,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => terms::DEFAULT.to_string(),
                        Err(_) => {
                            self.status = "Could not read dictionary".into();
                            return Task::none();
                        }
                    };
                    let raw = format!("{from}\t{to}\n{existing}");
                    if std::fs::create_dir_all(path.parent().unwrap()).and_then(|_| std::fs::write(path, &raw)).is_ok() {
                        self.glossary = terms::Terms::parse(&raw);
                        self.original = self.body.text();
                        self.status = "Correction saved to Dictionary".into();
                    } else {
                        self.status = "Could not save correction".into();
                    }
                }
            }
            Msg::SaveTerms => {
                let path = config().with_file_name("terms.tsv");
                let _ = std::fs::create_dir_all(path.parent().unwrap());
                let raw = self.dict.text().replace(" = ", "\t");
                if raw.lines().any(|l| {
                    !l.trim().is_empty()
                        && !l
                            .split_once('\t')
                            .is_some_and(|(a, b)| !a.trim().is_empty() && !b.trim().is_empty())
                }) {
                    self.status = "Use one phrase = term per line".into();
                } else if std::fs::write(path, &raw).is_ok() {
                    self.glossary = terms::Terms::parse(&raw);
                    self.page = 2;
                    self.status = "Dictionary saved".into()
                } else {
                    self.status = "Could not save dictionary".into()
                }
            }
            Msg::Switch(noise) if self.job.is_none() => {
                let (name, v) = if noise {
                    ("noise", &mut self.clean)
                } else {
                    ("tech", &mut self.tech)
                };
                let path = config().with_file_name(name);
                let _ = std::fs::create_dir_all(path.parent().unwrap());
                if std::fs::write(path, if *v { "off" } else { "on" }).is_ok() {
                    *v = !*v;
                } else {
                    self.status = "Could not save setting".into()
                }
            }
            Msg::Duplicate(i) => {
                self.status = "Copied".into();
                return iced::clipboard::write(self.history[i].1.clone());
            }
            Msg::Select(i) if self.job.is_none() => {
                self.selected = Some(i);
                self.original = self.history[i].1.clone();
                self.body = text_editor::Content::with_text(&self.original);
                self.page = 4;
            }
            Msg::Capture if self.job.is_none() && self.target.is_none() => {
                self.testing = None;
                self.capturing = !self.capturing;
                self.key_status.clear();
            }
            Msg::TestShortcut if self.job.is_none() && self.target.is_none() => {
                self.capturing = false;
                self.key_status.clear();
                if self.testing.take().is_none() {
                    if self.keys.is_some() {
                        self.testing = Some((std::time::Instant::now(),false));
                    } else {
                        self.key_status = "Enable an available shortcut first".into();
                    }
                }
            }
            Msg::KeyInput(code,mods) if self.capturing => {
                if let Some(name) = shortcut::capture(code,mods) {
                    if name == "Escape" { return self.update(Msg::Capture); }
                    return self.update(Msg::Shortcut(name));
                }
            }
            Msg::Shortcut(name) if self.job.is_none() && self.target.is_none() => {
                self.testing = None;
                self.capturing = false;
                if name != "Off" && !shortcut::valid(&name) {
                    self.key_status = "Use a modifier with a key, or F1–F24. Avoid paste and quit shortcuts.".into();
                    return Task::none();
                }
                if name == self.shortcut && self.keys.is_some() {
                    self.key_status = "Shortcut already active".into();
                    return Task::none();
                }
                self.keys = None;
                let candidate = key(&name);
                if name != "Off" && candidate.is_none() {
                    self.keys = key(&self.shortcut);
                    self.key_status = "Unavailable or reserved. Try a different combination.".into();
                    return Task::none();
                }
                let path = config();
                if std::fs::create_dir_all(path.parent().unwrap())
                    .and_then(|_| std::fs::write(path, &name)).is_err() {
                    drop(candidate);
                    self.keys = key(&self.shortcut);
                    self.key_status = "Could not save shortcut".into();
                } else {
                    self.keys = candidate;
                    self.shortcut = name;
                    self.key_status.clear();
                }
            }
            Msg::Open => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Audio", &["wav", "mp3", "flac", "m4a", "aac"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_owned())
                    },
                    Msg::File,
                );
            }
            Msg::File(Some(p)) => self.start(Some(p)),
            Msg::Mic => self.start(None),
            Msg::Lang(l) if self.job.is_none() => {
                self.english = l == "English";
                let path = config().with_file_name("language");
                let _ = std::fs::create_dir_all(path.parent().unwrap());
                let _ = std::fs::write(path, if self.english { "en" } else { "fa" });
            }
            Msg::Stop => {
                if let Some(j) = &self.job {
                    j.stop.store(true, Ordering::Relaxed);
                    self.status = "Stopping…".into()
                }
            }
            #[cfg(any(target_os="windows",target_os="macos"))]
            Msg::NativeKey((id,pressed)) => {
                if self.keys.as_mut().is_some_and(|k| k.accept(id,pressed)) {
                    self.shortcut_event(Some(pressed));
                }
            }
            Msg::Tick => {
                #[cfg(target_os = "linux")]
                if self
                    .socket
                    .as_ref()
                    .is_some_and(|s| s.recv(&mut [0u8; 8]).is_ok())
                {
                    self.hidden = false;
                    if self.job.is_some() {
                        self.body = text_editor::Content::with_text(&self.draft);
                    }
                    return iced::window::get_oldest().and_then(|id| {
                        iced::window::change_mode(id, iced::window::Mode::Windowed)
                            .chain(iced::window::gain_focus(id))
                    });
                }
                #[cfg(not(any(target_os="windows",target_os="macos")))]
                {
                    let edge = self.keys.as_mut().and_then(Keys::edge);
                    self.shortcut_event(edge);
                }
                #[cfg(any(target_os="windows",target_os="macos"))]
                if self.testing.is_some() { self.shortcut_event(None); }
                #[cfg(target_os = "macos")]
                self.indicator.update(
                    self.dictating || self.pending.is_some(),
                    self.job.as_ref().is_none_or(|j| j.stop.load(Ordering::Relaxed)),
                    self.level,
                    &self.status,
                    self.preview,
                );
                if let Some(k) = self.keys.as_mut() {
                    if self.target.is_some() {
                        let finishing = self
                            .job
                            .as_ref()
                            .is_none_or(|j| j.stop.load(Ordering::Relaxed));
                        let _ = k.meter(self.level, self.phase, finishing, &self.draft, &self.committed, self.preview);
                    } else {
                        k.hide();
                    }
                }
                if let Some(w) = self.target {
                    if self.pending.is_some() && self.keys.as_ref().is_some_and(|keys| keys.focus()==Some(w) && keys.modifiers_down())
                        && self.paste_since.is_some_and(|start| start.elapsed()<Duration::from_secs(3)) {
                        return Task::none();
                    }
                    let ok = self.keys.as_mut().is_some_and(|keys| {
                        keys.focus() == Some(w)
                            && (self.pending.is_none()
                                || keys.paste(w, self.pending.as_deref().unwrap()).is_ok())
                    });
                    if !ok {
                        self.target = None;
                        self.pending = None;
                        // Losing a paste destination must not truncate the recording.
                        if self.job.is_none() {
                            self.status = "Paste unavailable • open the transcript in History".into();
                            #[cfg(target_os = "macos")]
                            if !Keys::paste_allowed() {
                                self.status = macos::PASTE_ACCESS.into();
                            }
                        }
                    } else if self.pending.take().is_some() {
                        self.target = None;
                        return Task::none();
                    }
                }
                if self.job.is_some() || self.target.is_some() {
                    self.phase = self.phase.wrapping_add(1);
                }

                self.level *= 0.64;
                if let Some(j) = &self.job {
                    loop {
                        match j.rx.try_recv() {
                            Ok(s) => {
                                if let Some(l) = s.strip_prefix("#level:") {
                                    self.level = self.level.max(l.parse().unwrap_or(0.));
                                    continue;
                                }
                                let partial = s.strip_prefix("#partial:");
                                if partial.is_none() && s.starts_with('#') {
                                    self.status = s[1..].into()
                                } else {
                                    let s = partial.unwrap_or(&s);
                                    if partial.is_none() { self.committed = s.to_owned(); }
                                    self.draft = s.to_owned();
                                    if !self.hidden {
                                        self.body = text_editor::Content::with_text(&s)
                                    }
                                }
                            }
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(_) => {
                                #[cfg(target_os = "linux")]
                                if self.target.is_some() && self.status.starts_with("Error") {
                                    notify(&self.status);
                                }
                                if !self.draft.trim().is_empty() {
                                    self.history.insert(
                                        0,
                                        (std::time::Instant::now(), self.draft.clone(), self.mic),
                                    );
                                    self.selected = Some(0);
                                }
                                if self.status == "Loading model…" {
                                    self.status = "Ready".into();
                                }
                                if self.target.is_some() {
                                    self.pending = dictate::final_text(self.status == "Ready", &self.draft);
                                    if let Some(text) = &self.pending {
                                        self.paste_since = Some(std::time::Instant::now());
                                        if !self.keys.as_mut().is_some_and(|k| k.stage(text.clone())) {
                                            self.pending = None;
                                            self.target = None;
                                            self.status = "Clipboard unavailable".into();
                                        }
                                    } else {
                                        self.target = None;
                                    }
                                }
                                if self.dictating && self.target.is_none() && self.status == "Ready" {
                                    self.status = if self.draft.trim().is_empty() {
                                        "No speech detected".into()
                                    } else { "Saved in History • no active paste destination".into() };
                                }
                                self.dictating = false;
                                self.level = 0.;
                                self.job = None;
                                break;
                            }
                        }
                    }
                }

            }
            Msg::Edit(a) => {
                if self.job.is_none() || !a.is_edit() {
                    let edit = a.is_edit();
                    self.body.perform(a);
                    if edit {
                        if let Some(i) = self.selected {
                            self.history[i].1 = self.body.text();
                        }
                    }
                }
            }
            Msg::Copy => {
                self.status = "Copied".into();
                return iced::clipboard::write(self.body.text());
            }
            Msg::Save => {
                let s = self.body.text();
                return Task::perform(
                    async move {
                        if let Some(f) = rfd::AsyncFileDialog::new()
                            .set_file_name("Transcript.txt")
                            .save_file()
                            .await
                        {
                            match f.write(s.as_bytes()).await {
                                Ok(_) => "Saved".into(),
                                Err(e) => e.to_string(),
                            }
                        } else {
                            "Ready".into()
                        }
                    },
                    Msg::Saved,
                );
            }
            Msg::Saved(s) => self.status = s,
            _ => {}
        }
        Task::none()
    }
    fn shortcut_event(&mut self, edge: Option<bool>) {
        if self.capturing {
            if edge == Some(true) {
                self.capturing = false;
                self.key_status = "Shortcut already active".into();
            }
            return;
        }
        if let Some((start, pressed)) = self.testing {
            match edge {
                Some(true) => self.testing = Some((start,true)),
                Some(false) if pressed => {
                    self.testing = None;
                    self.key_status = "Passed • press and release detected".into();
                }
                _ if start.elapsed() > Duration::from_secs(15) => {
                    self.testing = None;
                    self.key_status = "Test timed out. Check system shortcuts or try another key.".into();
                }
                _ => {}
            }
            return;
        }
        if edge == Some(true) && self.job.is_none() && self.target.is_none() {
            let target = self.keys.as_ref().and_then(Keys::focus);
            self.start(None);
            self.dictating = true;
            self.target = target;
        }
        if edge == Some(false) && self.dictating {
            if let Some(j) = &self.job {
                j.stop.store(true, Ordering::Relaxed);
            }
        }
    }
    fn start(&mut self, p: Option<PathBuf>) {
        if self.job.is_some() {
            return;
        }
        self.mic = p.is_none();
        self.page = if self.mic { 0 } else { 1 };
        self.selected = None;
        self.body = text_editor::Content::new();
        self.draft.clear();
        self.committed.clear();

        let clean = self.clean;
        let terms = if self.tech && !self.english {
            self.glossary.clone()
        } else {
            terms::Terms::default()
        };
        let lang = if self.english { "en" } else { "fa" };
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.job = Some(Job {
            rx,
            stop: stop.clone(),
        });
        self.status = "Loading model…".into();
        std::thread::spawn(move || {
            #[cfg(any(test,feature="shortcut-smoke"))]
            if cfg!(test) || std::env::var_os("NEVISA_UI_TEST").is_some() {
                for phrase in ["سلام", "سلام دنیا", "سلام دنیا امروز", "سلام دنیا امروز خوبه"]
                {
                    tx.send(phrase.to_owned()).unwrap();
                    std::thread::sleep(Duration::from_millis(230));
                }
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                tx.send("سلام دنیا امروز خوبه تمام".into()).unwrap();
                return;
            }
            let result = audio::run(p, lang, &tx, &stop, clean, terms);
            let _ = tx.send(match result {
                Ok(_) => "#Ready".into(),
                Err(e) => format!("#Error • {e}"),
            });
        });
    }
    fn view(&self) -> iced::Element<'_, Msg> {
        if self.hidden {
            return Space::new(1, 1).into();
        }
        let idle = self.job.is_none() && self.target.is_none();
        let voice = self.page == 0;
        let active = self.job.is_some();
        let lang = if self.english { "English" } else { "Persian" };
        let header = row![
            action(0xe12d, "", Msg::Toggle, 0),
            Space::with_width(Fill),
            icon(0xe55e, 23).color(BLUE),
            label("nevisa", 21).color(INK),
            text("desktop").size(16).color(BLUE),
            Space::with_width(Fill),
            action(0xe46c, "", Msg::Page(2), 0)
        ]
        .align_y(iced::Center)
        .spacing(5);
        let mut sidebar = column![
            text("WORKSPACE").size(10).color(MUTE),
            row![icon(0xe1fe, 16).color(BLUE), label("Personal", 14)]
                .spacing(10)
                .align_y(iced::Center),
            Space::with_height(9)
        ]
        .spacing(9);
        for (i, (glyph, title)) in [
            (0xe283, "Voice Typing"),
            (0xe30d, "Audio Files"),
            (0xe157, "Settings"),
        ]
        .into_iter()
        .enumerate()
        {
            sidebar = sidebar.push(
                action(
                    glyph,
                    title,
                    Msg::Page(i),
                    if self.page == i { 1 } else { 0 },
                )
                .width(Fill),
            );
        }
        sidebar = sidebar.push(Space::with_height(Fill)).push(
            action(
                0xe082,
                "Help",
                Msg::Page(3),
                if self.page == 3 { 1 } else { 0 },
            )
            .width(Fill),
        );
        let side = container(sidebar).padding([17, 12]).width(191);
        let mut content = column![].spacing(20);
        if self.page == 5 {
            content = content
                .push(row![
                    action(0xe04c, "Cancel", Msg::Page(2), 0),
                    Space::with_width(Fill),
                    action(0xe070, "Save", Msg::SaveTerms, 2)
                ])
                .push(
                    text(format!(
                        "Technical dictionary   ·   {} entries",
                        self.dict.line_count().saturating_sub(1)
                    ))
                    .size(20),
                )
                .push(
                    text("One phrase = term per line. Separate alternate pronunciations with |.")
                        .size(14),
                )
                .push(
                    text_editor(&self.dict)
                        .height(Fill)
                        .padding(12)
                        .on_action(Msg::Dict),
                );
        } else if self.page == 2 {
            content = content.push(label("Settings", 24));
            let keys = row![
                action(0, if self.capturing {"Cancel"} else {"Set shortcut"}, Msg::Capture, 2),
                action(0, if self.testing.is_some() {"Stop test"} else {"Test shortcut"}, Msg::TestShortcut, 1),
                action(0,"F8",Msg::Shortcut("F8".into()),0),
                action(0,"Off",Msg::Shortcut("Off".into()),0)
            ].spacing(6);
            let hint = if self.capturing { "Press a combination now. Esc cancels." }
                else if let Some((_,pressed)) = self.testing {
                    if pressed {"Detected • release the key"} else {"Test here within 15 seconds. Leaving this window ends the test."}
                } else if !self.key_status.is_empty() { self.key_status.as_str() }
                else if self.shortcut == "Off" { "Global shortcut disabled" }
                else if self.keys.is_some() { "Global shortcut enabled • hold to speak, release to paste" }
                else { "Unavailable. Try another key. Linux requires X11." };
            content = content.push(block(
                column![
                    row![label("Keyboard shortcut",16),Space::with_width(Fill),text(shortcut::display(&self.shortcut)).size(16).color(BLUE)],
                    text(if cfg!(target_os="macos") { "Privacy & Security: allow Microphone and Device Control and Data Access (Accessibility) for Nevisa." }
                        else { "Try Ctrl + Shift + K or a function key. Keep Nevisa running." }).size(14).color(MUTE),
                    keys,
                    text(hint)
                    .size(13)
                    .color(BLUE)
                ]
                .spacing(12),
            ));
            content = content.push(block(
                column![
                    label("Speech language", 16),
                    row![
                        action(
                            0xe0eb,
                            "Persian",
                            Msg::Lang("Persian"),
                            if !self.english { 2 } else { 0 }
                        ),
                        action(
                            0xe0eb,
                            "English",
                            Msg::Lang("English"),
                            if self.english { 2 } else { 0 }
                        )
                    ]
                    .spacing(8)
                ]
                .spacing(12),
            ));
            content = content.push(block(
                column![
                    row![
                        label("Microphone noise reduction", 15),
                        Space::with_width(Fill),
                        action(
                            0,
                            if self.clean { "On" } else { "Off" },
                            Msg::Switch(true),
                            if self.clean { 2 } else { 0 }
                        )
                    ]
                    .align_y(iced::Center),
                    row![
                        label("Persian + technical English", 15),
                        Space::with_width(Fill),
                        action(0, "Dictionary", Msg::Page(5), 1),
                        action(
                            0,
                            if self.tech { "On" } else { "Off" },
                            Msg::Switch(false),
                            if self.tech { 2 } else { 0 }
                        )
                    ]
                    .spacing(8)
                    .align_y(iced::Center)
                ]
                .spacing(10),
            ));
            content = content.push(row![label("Voice preview", 15), Space::with_width(Fill),
                action(0, "Appearance", Msg::Page(6), 1)].align_y(iced::Center));
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                content = content.push(
                    row![
                        text("Closing the window keeps voice typing active.")
                            .size(13)
                            .color(MUTE),
                        Space::with_width(Fill),
                        action(0xe1b1, "Quit Nevisa", Msg::Quit, 0)
                    ]
                    .align_y(iced::Center),
                );
            }
        } else if self.page == 6 {
            content = content.push(row![action(0xe04c,"Settings",Msg::Page(2),0), label("Voice preview", 22)].spacing(14).align_y(iced::Center));
            for (slot, (title, options)) in [
                ("Text size", ["Regular","Small","Large"]),
                ("Accent", ["Mint","Sky","Lilac"]),
                ("Position", ["Pointer","Top","Bottom"]),
            ].into_iter().enumerate() {
                let mut controls = row![label(title, 15), Space::with_width(Fill)].align_y(iced::Center).spacing(6);
                for (i,name) in options.into_iter().enumerate() {
                    controls = controls.push(action(0,name,Msg::Preview(slot,i as u8),if self.preview[slot]==i as u8 {2} else {0}));
                }
                content = content.push(block(column![controls]));
            }
            content = content.push(text("Changes apply on the next recording. Audio stays on this device. Voice typing replaces your clipboard. Saved corrections stay in Dictionary.").size(14).color(MUTE));
        } else if self.page == 3 {
            content = content.push(label("Help", 24));
            for (head, body) in [
                (
                    "01   Choose your language",
                    "Select Persian or English in Settings before you start.",
                ),
                (
                    "02   Type in another app",
                    "Focus a text field and hold the shortcut while speaking. Release to finish. Keep the same field focused.",
                ),
                (
                    "03   Save a transcript",
                    "Open a recent transcript to edit it, copy it or save a TXT file. The list clears when you quit Nevisa.",
                ),
            ] {
                content = content.push(block(
                    column![label(head, 16), text(body).size(15).color(MUTE)].spacing(10),
                ));
            }
        } else if self.page == 4 {
            let back = if self.selected.is_some_and(|i| !self.history[i].2) {
                1
            } else {
                0
            };
            content = content.push(
                row![
                    action(0xe04c, "Back", Msg::Page(back), 0),
                    Space::with_width(Fill),
                    action(0xe0a2, "Copy", Msg::Copy, 1),
                    action(0xe0b6, "Save TXT", Msg::Save, 2)
                ]
                .spacing(8),
            );
            if self.tech && !self.english {
                if let Some((from,to)) = persian::correction(&self.original, &self.body.text()) {
                    content = content.push(row![text(format!("{from}  →  {to}")).width(Fill),
                        action(0,"Learn correction",Msg::Learn,2)].align_y(iced::Center).spacing(8));
                }
            }
            content = content.push(
                text_editor(&self.body)
                    .height(Fill)
                    .padding(18)
                    .size(18)
                    .on_action(Msg::Edit),
            );
        } else {
            let mut tools = row![
                label(if voice { "Voice Typing" } else { "Audio Files" }, 22),
                Space::with_width(Fill),
                action(0xe0eb, lang, Msg::Page(2), 0)
            ]
            .align_y(iced::Center)
            .spacing(8);
            if active {
                tools = tools.push(action(0xe16a, "Stop", Msg::Stop, 3));
            } else if idle {
                tools = tools.push(if voice {
                    action(0xe11b, "Record", Msg::Mic, 2)
                } else {
                    action(0xe19d, "Import", Msg::Open, 2)
                });
            }
            content = content.push(tools);
            if active {
                let mut wave = row![].align_y(iced::Center).spacing(4);
                for i in 0..22 {
                    wave = wave.push(
                        container(Space::new(
                            3,
                            4. + self.level
                                * 38.
                                * (i as f32 * 0.7 + self.phase as f32 * 0.42).sin().abs(),
                        ))
                        .style(|_| panel(BLUE, 2.)),
                    )
                }
                content = content.push(block(
                    column![
                        row![
                            wave,
                            label(
                                if self.mic {
                                    "Listening"
                                } else {
                                    "Transcribing"
                                },
                                16
                            )
                        ]
                        .spacing(16)
                        .align_y(iced::Center),
                        text_editor(&self.body).height(130).on_action(Msg::Edit)
                    ]
                    .spacing(9),
                ));
            } else {
                let mut banner = row![].spacing(12).align_y(iced::Center);
                if voice && self.keys.is_some() {
                    banner = banner
                        .push(label("Start voice typing by holding", 19))
                        .push(
                            button(text(shortcut::display(&self.shortcut)).size(15))
                                .padding([8, 14])
                                .style(|_, s| btn(4, s))
                                .on_press(Msg::Page(2)),
                        );
                } else {
                    banner = banner.push(label(
                        if voice {
                            "Record here or set a shortcut in Settings"
                        } else {
                            "Import a recording from your device"
                        },
                        17,
                    ));
                }
                content = content.push(
                    container(banner)
                        .center_x(Fill)
                        .center_y(88)
                        .style(|_| panel(SOFT, 12.)),
                );
            }
            let mut list = column![].spacing(4);
            let mut count = 0;
            for (i, (at, s, mic)) in self
                .history
                .iter()
                .enumerate()
                .filter(|(_, v)| v.2 == voice)
            {
                count += 1;
                let mins = at.elapsed().as_secs() / 60;
                let when = if mins == 0 {
                    "Now".into()
                } else {
                    format!("{}m ago", mins)
                };
                let mut preview = s.split_whitespace().collect::<Vec<_>>().join(" ");
                if let Some((k, _)) = preview.char_indices().nth(110) {
                    preview.truncate(k);
                    preview.push('…');
                }
                let entry = row![
                    text(when).size(12).color(MUTE).width(69),
                    text(preview)
                        .size(15)
                        .shaping(iced::widget::text::Shaping::Advanced)
                        .width(Fill),
                    icon(if *mic { 0xe11b } else { 0xe30d }, 16).color(MUTE)
                ]
                .align_y(iced::Center)
                .spacing(10);
                list = list
                    .push(
                        row![
                            button(entry)
                                .width(Fill)
                                .padding([17, 8])
                                .style(|_, s| btn(0, s))
                                .on_press(Msg::Select(i)),
                            action(0xe0a2, "", Msg::Duplicate(i), 0)
                        ]
                        .align_y(iced::Center),
                    )
                    .push(iced::widget::horizontal_rule(1));
            }
            content = content.push(
                row![
                    label(
                        if voice {
                            "Recent dictations"
                        } else {
                            "Recent files"
                        },
                        15
                    ),
                    Space::with_width(Fill),
                    text("This session").size(13).color(MUTE)
                ]
                .align_y(iced::Center),
            );
            if count == 0 {
                let empty = column![
                    container(icon(if voice { 0xe55e } else { 0xe30d }, 30).color(BLUE))
                        .center_x(62)
                        .center_y(62)
                        .style(|_| panel(TINT, 22.)),
                    label(
                        if voice {
                            "No dictations yet"
                        } else {
                            "No files yet"
                        },
                        18
                    ),
                    text(if voice {
                        "Your voice notes will appear here."
                    } else {
                        "WAV, MP3, FLAC, M4A and AAC"
                    })
                    .size(14)
                    .color(MUTE)
                ]
                .align_x(iced::Center)
                .spacing(12);
                content = content.push(container(empty).center_x(Fill).center_y(Fill));
            } else {
                content = content.push(scrollable(list).height(Fill));
            }
        }
        let mut frame = row![];
        if !self.collapsed {
            frame = frame.push(side);
        }
        let foot = row![
            icon(0xe1fe, 15).color(BLUE),
            text("On device").size(12).color(MUTE),
            Space::with_width(Fill),
            text(&self.status).size(12).color(MUTE)
        ]
        .spacing(7)
        .align_y(iced::Center);
        let page = if matches!(self.page, 2 | 6) {
            column![scrollable(content).height(Fill), foot]
        } else {
            column![content.height(Fill), foot]
        }
        .spacing(14);
        frame = frame.push(
            container(page)
                .padding([24, 28])
                .height(Fill)
                .width(Fill)
                .style(|_| panel(Color::WHITE, 19.)),
        );
        container(column![header, frame.height(Fill)].spacing(8))
            .padding(12)
            .style(|_| panel(CLOUD, 0.).color(INK))
            .into()
    }
}
const INK: Color = iced::color!(0x19335c);
const BLUE: Color = iced::color!(0x1869dc);
const MUTE: Color = iced::color!(0x647895);
const TINT: Color = iced::color!(0xe2eeff);
const SOFT: Color = iced::color!(0xeff3f8);
const CLOUD: Color = iced::color!(0xf6f8fb);
fn panel(c: Color, r: f32) -> container::Style {
    container::Style::default()
        .background(c)
        .border(Border::default().rounded(r))
}
fn label(s: &str, n: u16) -> iced::widget::Text<'_> {
    text(s)
        .font(Font {
            weight: iced::font::Weight::Bold,
            ..Font::with_name("Inter")
        })
        .size(n)
}
fn icon(c: u32, n: u16) -> iced::widget::Text<'static> {
    text(char::from_u32(c).unwrap().to_string())
        .font(Font::with_name("lucide"))
        .size(n)
}
fn block<'a>(body: iced::widget::Column<'a, Msg>) -> iced::widget::Container<'a, Msg> {
    container(body)
        .width(Fill)
        .padding(18)
        .style(|_| panel(SOFT, 12.))
}
fn action(c: u32, s: &'static str, msg: Msg, kind: u8) -> iced::widget::Button<'static, Msg> {
    let mut r = row![].align_y(iced::Center).spacing(10);
    if c != 0 {
        r = r.push(icon(c, 17))
    }
    if !s.is_empty() {
        r = r.push(text(s).size(14))
    }
    button(r)
        .padding([11, 13])
        .on_press(msg)
        .style(move |_, status| btn(kind, status))
}
fn btn(kind: u8, status: button::Status) -> button::Style {
    let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let (bg, fg) = match kind {
        1 => (TINT, BLUE),
        2 => (if hover { INK } else { BLUE }, Color::WHITE),
        3 => (iced::color!(0xce4057), Color::WHITE),
        4 => (Color::WHITE, INK),
        _ => (if hover { TINT } else { Color::TRANSPARENT }, INK),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: Border::default().rounded(8),
        ..Default::default()
    }
}
