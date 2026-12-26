use std::io;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::config::{self, Config};
use crate::panel::{self, Panel};
use crate::tools_window::{self, Mode};
use crate::{
    quick::{self, Quick},
    widget, win,
};
#[path = "palette.rs"]
mod palette;
#[path = "prompt.rs"]
mod prompt;
const SUMMON: u32 = 20;
const CHECK: usize = 8;
use std::time::Instant;

const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("IrisTiny.Avatar");
const INSTANCE: windows_sys::core::PCWSTR = windows_sys::w!("Local\\IrisTiny.Desktop");
const TRAY: u32 = WM_APP + 1;
const SHOW: u32 = WM_APP + 2;
const FIT: u32 = WM_APP + 6;
const MATERIAL: u32 = WM_APP + 7;
const TRAY_MENU: u32 = WM_APP + 8;
const EXIT: u32 = WM_APP + 9;
const ATTACH_AVATAR: u32 = WM_APP + 50;
const DETACH_AVATAR: u32 = WM_APP + 51;
const BLOOM_TEST_PANEL: u32 = 61;

const BLOOM_DESKTOP: u32 = 21;
const BLOOM_VOICE: u32 = 23;
const AUTONOMY_OFF: u32 = 24;
const AUTONOMY_CALM: u32 = 25;
const AUTONOMY_NORMAL: u32 = 26;
const AUTONOMY_ACTIVE: u32 = 27;
const BLOOM_ADAPTATION: u32 = 28;
const BLOOM_RESET_HABITS: u32 = 29;
const BLOOM_MUSIC: u32 = 30;

const CLOCK: u32 = 11;
const STARTUP: u32 = 12;
const SELECT_IRIS: u32 = 13;
const QUIT: u32 = 14;
const SIT: u32 = 15;
const LIE: u32 = 16;
const STAND: u32 = 17;
const CALENDAR: u32 = 18;
const MEMORY: u32 = 19;

struct Instance(HANDLE);

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub fn run() -> io::Result<()> {
    let taskbar;
    let hwnd;
    let _instance;
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mutex = CreateMutexW(null(), 0, INSTANCE);
        let status = GetLastError();
        if mutex.is_null() {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        _instance = Instance(mutex);
        if status == ERROR_ALREADY_EXISTS {
            let existing = FindWindowW(CLASS, null());
            let avatar_host = std::env::args().any(|a| a == "--avatar-host");
            if !existing.is_null() && avatar_host {
                PostMessageW(existing, ATTACH_AVATAR, 0, 0);
            } else if !existing.is_null() && !config::startup_requested() {
                PostMessageW(existing, SHOW, 0, 0);
            }
            return Ok(());
        }
        win::register(CLASS, Some(avatar_proc))?;
        hwnd = win::popup(
            CLASS,
            "Iris Tiny",
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
        )?;
        taskbar = RegisterWindowMessageW(windows_sys::w!("TaskbarCreated"));
    }
    let mut app = App::new(hwnd, Config::load()?)?;
    loop {
        let Some(mut msg) = app.frames.next()? else {
            if let Err(e) = app.bloom_tick() {
                win::report(hwnd, e.to_string());
            }
            continue;
        };
        if msg.message == WM_QUIT {
            return Ok(());
        }
        if app.prompt.as_mut().is_some_and(|p| p.handle(&mut msg)) {
            continue;
        }
        if app.bloom.input(&msg) {
            if msg.message == WM_LBUTTONDOWN || msg.message == WM_LBUTTONUP {
                let _ = app.bloom_tick();
            }
            continue;
        }
        if app.bloom.owns(msg.hwnd) && msg.message == WM_RBUTTONUP {
            if let Err(e) = app.tray_menu() {
                win::report(hwnd, e.to_string());
            }
            continue;
        }
        if msg.hwnd == hwnd {
            if taskbar != 0 && msg.message == taskbar {
                let _ = app.tray.add();
                continue;
            }
            if app.handle(&msg) {
                continue;
            }
        }
        if let Some(action) = app.palette.input(&msg) {
            if action == quick::RESET {
                app.dismiss_tools();
            } else if quick::is_action(action)
                || matches!(action, quick::COPY | quick::REPLACE | quick::CLIPBOARD)
            {
                app.run_quick(action);
            } else if matches!(action, palette::MUTE | palette::SOUND) {
                // Keep both controls visible while the core confirms the change.
                if let Err(e) = app.command(action) {
                    app.dismiss_tools();
                    win::report(hwnd, e.to_string());
                }
            } else if action != 0 {
                app.palette.close(true);
                app.dismiss_tools();
                if let Err(e) = app.command(action) {
                    win::report(hwnd, e.to_string());
                }
            }
            continue;
        }
        if app.panel.handle(&mut msg, app.motion)
            || tools_window::handle_dialog_message(&mut msg)
            || crate::bloom::test_panel::dialog_message(&mut msg)
        {
            continue;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

struct App {
    hwnd: HWND,
    bloom: crate::bloom::Bloom,
    ipc: crate::ipc_client::IpcClient,
    hosted_by_iris: bool,
    desktop_visible: bool,
    frames: crate::bloom::clock::FrameClock,
    palette: palette::Palette,
    prompt: Option<prompt::Prompt>,
    feedback: Option<quick::Feedback>,
    shortcut: bool,
    panel: Panel,
    quick: Quick,
    target: HWND,
    speech_bubble: crate::speech_bubble::SpeechBubble,
    clock: Option<widget::Widget>,
    calendar: Option<widget::Widget>,
    memory: Option<widget::Widget>,
    tray: Tray,
    config: Config,
    motion: bool,
}

impl App {
    fn new(hwnd: HWND, config: Config) -> io::Result<Self> {
        // Shared by the editor and widgets, independently of the radial menu.
        let font = win::wide(config.exe.with_file_name("Geologica-Variable.ttf"));
        unsafe {
            use windows_sys::Win32::Graphics::Gdi::{AddFontResourceExW, FR_PRIVATE};
            AddFontResourceExW(font.as_ptr(), FR_PRIVATE, null());
        }
        let panel = Panel::new(hwnd)?;
        let tray = Tray::new(hwnd, config.exe.with_file_name("IrisTiny.ico"))?;
        let hosted_by_iris = std::env::args().any(|a| a == "--avatar-host");
        let mut app = Self {
            hwnd,
            bloom: crate::bloom::Bloom::new(
                config.settings_path.with_file_name("bloom-habits.json"),
                !config.settings.bloom_adaptation_disabled,
                config.settings.bloom_music,
            ),
            ipc: crate::ipc_client::IpcClient::start(),
            hosted_by_iris,
            desktop_visible: hosted_by_iris || config.settings.bloom_desktop,
            frames: crate::bloom::clock::FrameClock::new()?,
            panel,
            palette: palette::Palette::new()?,
            prompt: None,
            feedback: None,
            shortcut: unsafe {
                RegisterHotKey(
                    hwnd,
                    SUMMON as i32,
                    MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
                    VK_Q as u32,
                ) != 0
            },
            quick: Quick::default(),
            target: null_mut(),
            speech_bubble: crate::speech_bubble::SpeechBubble::new(hwnd)?,
            tray,
            config,
            clock: None,
            calendar: None,
            memory: None,
            motion: win::motion_enabled(),
        };
        for kind in [
            widget::Kind::Clock,
            widget::Kind::Calendar,
            widget::Kind::Memory,
        ] {
            if app.widget_visible(kind) {
                app.show_widget(kind)?;
            }
        }
        app.bloom
            .desktop(app.desktop_visible, app.config.settings.avatar_position)?;
        app.bloom_tick()?;
        Ok(app)
    }

    fn bloom_tick(&mut self) -> io::Result<()> {
        let start = Instant::now();
        if self.palette.visible {
            self.speech_bubble.hide();
            self.palette.update_voice(self.ipc.poll_state().map(Into::into));
            if self.palette.frame(&mut self.bloom, self.motion) {
                return self.frames.schedule(start, 12);
            }
            self.bloom.menu_close();
            if let Some(feedback) = self.feedback.take() {
                self.panel.update(self.hwnd, feedback, self.motion);
            }
        }
        let iris_state = self.ipc.poll_state();
        let (delay, position) = self.bloom.tick(
            self.motion,
            self.config.settings.bloom_voice,
            self.quick.busy(),
            self.config.settings.bloom_autonomy,
            iris_state.as_ref(),
        );
        let bubble_delay = self.speech_bubble.tick(
            self.bloom.desktop_anchor(),
            iris_state.as_ref(),
            self.motion,
        );
        let effective_delay = match (delay, bubble_delay) {
            (0, b) => b,
            (a, 0) => a,
            (a, b) => a.min(b),
        };
        self.frames.schedule(start, effective_delay)?;
        if let Some(position) = position {
            self.config.settings.avatar_position = Some(position);
            self.config.save()?;
        }
        Ok(())
    }

    fn summon(&mut self) -> io::Result<()> {
        if self.prompt.is_some()
            || (self.palette.visible && !self.palette.closing)
            || self.panel.open()
        {
            self.dismiss_tools();
            return Ok(());
        }
        self.target = unsafe { GetForegroundWindow() };
        self.quick = Quick::default();
        self.quick.prime(self.target);
        self.palette.configure(self.ipc.poll_state().map(Into::into));
        self.palette.open()?;
        self.feedback = None;
        self.bloom.menu_open();
        let dpi = self.palette.dpi;
        let [w, h] = crate::glass::SIZE.map(|v| panel::pixels(v, dpi));
        let center = self.palette.anchor;
        let pos = win::constrain(
            POINT {
                x: center.x - w / 2,
                y: center.y - h / 2,
            },
            [w, h],
            win::work_area(center),
        );
        self.panel.anchor = Some((pos, dpi));
        unsafe {
            SetTimer(self.hwnd, CHECK, 10, None);
        }
        self.bloom_tick()
    }

    fn dismiss_tools(&mut self) {
        self.prompt = None;
        if self.palette.visible {
            self.palette.close(false);
        }
        self.panel.anchor = None;
        self.panel.hide();
        self.feedback = None;
        self.quick = Quick::default();
        self.target = null_mut();
        unsafe {
            KillTimer(self.hwnd, CHECK);
        }
    }

    fn check_tools(&mut self) {
        if let Some(input) = &mut self.prompt {
            if !input.active() {
                self.dismiss_tools();
                return;
            }
            match input.poll() {
                Some(prompt::Event::Cancel) => self.dismiss_tools(),
                Some(prompt::Event::Open(cmd)) => {
                    self.dismiss_tools();
                    if let Err(e) = self.command(cmd) {
                        win::report(self.hwnd, e.to_string());
                    }
                }
                Some(prompt::Event::Submit(text, task)) => {
                    unsafe {
                        SetForegroundWindow(self.target);
                    }
                    self.prompt = None;
                    let view = self.quick.submit(text, task, Some(&self.ipc));
                    self.show_feedback(view);
                }
                None => {}
            }
            return;
        }
        let foreground = unsafe { GetForegroundWindow() };
        let outside = unsafe {
            GetAsyncKeyState(VK_LBUTTON as i32) < 0 || GetAsyncKeyState(VK_RBUTTON as i32) < 0
        };
        if (!self.palette.visible && !self.panel.open())
            || unsafe { GetAsyncKeyState(VK_ESCAPE as i32) < 0 }
            || (!foreground.is_null() && foreground != self.target)
            || (outside && !self.palette.contains_cursor() && !self.panel.contains_cursor())
        {
            self.dismiss_tools();
            return;
        }
        if let Some(selected) = self.quick.context() {
            self.palette.context(selected);
        }
        if let Some(feedback) = self.quick.poll(Some(&self.ipc)) {
            self.palette.context(self.quick.captured_selection());
            if self.quick.needs_input {
                let (action, text) = self.quick.input();
                let title = action.checked_sub(quick::CUSTOM)
                    .and_then(|i| self.palette.menu.custom.get(i as usize))
                    .map(|c| c.name.as_str());
                match prompt::Prompt::show(self.palette.anchor, self.palette.dpi, action, text, title, self.quick.partial) {
                    Ok(input) => {
                        self.prompt = Some(input);
                        self.feedback = None;
                        self.panel.hide();
                        if self.palette.visible {
                            self.palette.hide();
                            self.bloom.menu_close();
                        }
                    }
                    Err(e) => {
                        self.dismiss_tools();
                        win::report(self.hwnd, e.to_string());
                    }
                }
            } else {
                self.show_feedback(feedback);
            }
        }
    }

    fn show_feedback(&mut self, feedback: quick::Feedback) {
        if self.palette.visible {
            if !self.palette.closing && self.palette.answer(&feedback) {
                return;
            }
            self.feedback = Some(feedback);
            self.palette.close(true);
        } else {
            self.panel.update(self.hwnd, feedback, self.motion);
        }
    }

    fn run_quick(&mut self, cmd: u32) {
        if cmd == quick::RESET {
            self.dismiss_tools();
        } else if self.panel.open() || (self.palette.visible && !self.palette.closing) {
            self.quick.prepare(cmd, &self.palette.menu);
            let feedback = self.quick.run(cmd, self.target, self.hwnd, Some(&self.ipc));
            self.show_feedback(feedback);
        }
    }

    fn widget_visible(&self, kind: widget::Kind) -> bool {
        match kind {
            widget::Kind::Clock => self.config.settings.clock_visible,
            widget::Kind::Calendar => self.config.settings.calendar_visible,
            widget::Kind::Memory => self.config.settings.memory_visible,
        }
    }

    fn widget_position(&self, kind: widget::Kind) -> Option<[i32; 2]> {
        match kind {
            widget::Kind::Clock => self.config.settings.clock_position,
            widget::Kind::Calendar => self.config.settings.calendar_position,
            widget::Kind::Memory => self.config.settings.memory_position,
        }
    }

    fn get_widget(&mut self, kind: widget::Kind) -> io::Result<&mut widget::Widget> {
        match kind {
            widget::Kind::Clock => {
                if self.clock.is_none() {
                    self.clock = Some(widget::Widget::new(self.hwnd, kind)?);
                }
                Ok(self.clock.as_mut().expect("clock created"))
            }
            widget::Kind::Calendar => {
                if self.calendar.is_none() {
                    self.calendar = Some(widget::Widget::new(self.hwnd, kind)?);
                }
                Ok(self.calendar.as_mut().expect("calendar created"))
            }
            widget::Kind::Memory => {
                if self.memory.is_none() {
                    self.memory = Some(widget::Widget::new(self.hwnd, kind)?);
                }
                Ok(self.memory.as_mut().expect("memory widget created"))
            }
        }
    }

    fn show_widget(&mut self, kind: widget::Kind) -> io::Result<()> {
        let position = self.widget_position(kind);
        self.get_widget(kind)?.show(position);
        Ok(())
    }

    fn toggle_widget(&mut self, kind: widget::Kind) -> io::Result<()> {
        if self.widget_visible(kind) {
            let widget = match kind {
                widget::Kind::Clock => self.clock.as_ref(),
                widget::Kind::Calendar => self.calendar.as_ref(),
                widget::Kind::Memory => self.memory.as_ref(),
            };
            if let Some(widget) = widget {
                widget.hide();
            }
        } else {
            self.show_widget(kind)?;
        }
        match kind {
            widget::Kind::Clock => {
                self.config.settings.clock_visible = !self.config.settings.clock_visible
            }
            widget::Kind::Calendar => {
                self.config.settings.calendar_visible = !self.config.settings.calendar_visible
            }
            widget::Kind::Memory => {
                self.config.settings.memory_visible = !self.config.settings.memory_visible
            }
        }
        self.config.save()
    }

    fn select_iris(&mut self) -> io::Result<Option<PathBuf>> {
        let Some(path) = win::select_iris(self.hwnd)? else {
            return Ok(None);
        };
        if !config::valid_iris(&path) {
            return Err(io::Error::other("Выберите файл Iris.exe"));
        }
        self.config.settings.iris = Some(path.clone());
        self.config.save()?;
        Ok(Some(path))
    }

    fn open_iris(&mut self) -> io::Result<()> {
        if self.ipc.is_connected() {
            self.ipc.request_open_main_ui();
            self.dismiss_tools();
            return Ok(());
        }
        let path = match self.config.iris() {
            Some(path) => Some(path),
            None => self.select_iris()?,
        };
        if let Some(path) = path {
            config::launch_iris(&path)?;
            self.dismiss_tools();
        }
        Ok(())
    }

    fn command(&mut self, command: u32) -> io::Result<()> {
        match command {
            SUMMON => self.summon()?,
            palette::PROGRAMS => {
                if self.ipc.is_connected() {
                    if !self.ipc.control(iris_ipc::IpcRequest::OpenPrograms) {
                        return Err(io::Error::other("Не удалось открыть программы в Iris"));
                    }
                } else {
                    let path = match self.config.iris() {
                        Some(path) => Some(path),
                        None => self.select_iris()?,
                    };
                    if let Some(path) = path {
                        config::launch_iris_with_args(&path, &["--programs"])?;
                    }
                }
            }
            palette::VOICE | palette::MUTE | palette::SOUND => {
                let Some(state) = self.palette.voice else {
                    return Err(io::Error::other("Для управления голосом запустите Iris"));
                };
                let request = match command {
                    palette::VOICE => iris_ipc::IpcRequest::ToggleVoice { active: Some(!state.active) },
                    palette::MUTE if state.active => iris_ipc::IpcRequest::ToggleMute { muted: Some(!state.mic_off) },
                    palette::SOUND if state.active => iris_ipc::IpcRequest::SetSoundMuted { muted: !state.sound_off },
                    _ => return Ok(()),
                };
                if !self.ipc.control(request) {
                    return Err(io::Error::other("Для управления голосом запустите Iris"));
                }
            }
            palette::GREET => self.bloom.greet(),
            palette::BUD => self.bloom.curl_bud(5.),
            BLOOM_TEST_PANEL => {
                if self.desktop_visible {
                    self.bloom.show_test_panel(self.hwnd)?;
                } else {
                    win::report(self.hwnd, "Сначала включи «Bloom на рабочем столе».");
                }
            }
            panel::EDITOR | panel::FILES => {
                self.dismiss_tools();
                let mode = if command == panel::EDITOR {
                    Mode::Editor
                } else {
                    Mode::Files
                };
                win::move_to(self.hwnd, win::cursor());
                tools_window::show(self.hwnd, mode)?;
            }
            panel::OPEN_IRIS => self.open_iris()?,
            BLOOM_DESKTOP => {
                let show = !self.desktop_visible;
                self.bloom
                    .desktop(show, self.config.settings.avatar_position)?;
                self.desktop_visible = show;
                self.config.settings.bloom_desktop = show;
                self.bloom_tick()?;
                self.config.save()?;
            }
            BLOOM_VOICE => {
                self.config.settings.bloom_voice = !self.config.settings.bloom_voice;
                self.bloom_tick()?;
                self.config.save()?;
            }
            BLOOM_MUSIC => {
                let previous = self.config.settings.bloom_music;
                self.config.settings.bloom_music = !previous;
                if let Err(error) = self.config.save() {
                    self.config.settings.bloom_music = previous;
                    return Err(error);
                }
                self.bloom.set_music(!previous);
                self.bloom_tick()?;
            }
            BLOOM_ADAPTATION => {
                let disabled = self.config.settings.bloom_adaptation_disabled;
                self.bloom.set_adaptation(disabled)?;
                self.config.settings.bloom_adaptation_disabled = !disabled;
                if let Err(error) = self.config.save() {
                    self.config.settings.bloom_adaptation_disabled = disabled;
                    self.bloom.set_adaptation(!disabled)?;
                    return Err(error);
                }
            }
            BLOOM_RESET_HABITS => {
                let answer = unsafe {
                    MessageBoxW(
                        self.hwnd,
                        win::wide("Сбросить накопленные привычки Bloom?").as_ptr(),
                        win::wide("Привычки Bloom").as_ptr(),
                        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                    )
                };
                if answer == IDYES {
                    self.bloom.reset_habits()?;
                }
            }
            AUTONOMY_OFF | AUTONOMY_CALM | AUTONOMY_NORMAL | AUTONOMY_ACTIVE => {
                self.config.settings.bloom_autonomy = match command {
                    AUTONOMY_OFF => config::Autonomy::Off,
                    AUTONOMY_CALM => config::Autonomy::Calm,
                    AUTONOMY_NORMAL => config::Autonomy::Normal,
                    _ => config::Autonomy::Active,
                };
                self.config.save()?;
                self.bloom_tick()?;
            }
            CLOCK => self.toggle_widget(widget::Kind::Clock)?,
            CALENDAR => self.toggle_widget(widget::Kind::Calendar)?,
            MEMORY => self.toggle_widget(widget::Kind::Memory)?,
            STARTUP => {
                config::set_autostart(&self.config.exe, !config::has_autostart(&self.config.exe))?
            }
            SELECT_IRIS => {
                self.select_iris()?;
            }
            QUIT => {
                if tools_window::can_quit() {
                    unsafe { PostQuitMessage(0) };
                }
            }
            SIT | LIE | STAND => {
                self.bloom.rest(match command {
                    SIT => 0.48,
                    LIE => 1.,
                    _ => 0.,
                });
                self.bloom_tick()?;
            }
            _ => {}
        }
        Ok(())
    }

    fn tray_menu(&mut self) -> io::Result<()> {
        self.dismiss_tools();
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return Err(io::Error::last_os_error());
        }
        let entry = |id, title, checked| unsafe {
            AppendMenuW(
                menu,
                MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED },
                id as usize,
                win::wide(title).as_ptr(),
            )
        };
        let previous = unsafe { GetForegroundWindow() };
        let action = unsafe {
            entry(
                SUMMON,
                if self.shortcut {
                    "Меню у курсора     Ctrl+Shift+Q"
                } else {
                    "Меню у курсора (сочетание занято)"
                },
                false,
            );
            entry(panel::OPEN_IRIS, "Открыть Iris", false);
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            entry(
                BLOOM_DESKTOP,
                "Bloom на рабочем столе",
                self.desktop_visible,
            );
            entry(
                BLOOM_VOICE,
                "Bloom реагирует на уровень микрофона",
                self.config.settings.bloom_voice,
            );
            entry(
                BLOOM_MUSIC,
                "Bloom слушает музыку с компьютера",
                self.config.settings.bloom_music,
            );
            entry(BLOOM_TEST_PANEL, "Проверка Bloom…", false);
            let autonomy = CreatePopupMenu();
            if !autonomy.is_null() {
                let mut selected = AUTONOMY_CALM;
                for (id, label, value) in [
                    (AUTONOMY_OFF, "Выключена", config::Autonomy::Off),
                    (AUTONOMY_CALM, "Спокойная", config::Autonomy::Calm),
                    (AUTONOMY_NORMAL, "Обычная", config::Autonomy::Normal),
                    (AUTONOMY_ACTIVE, "Активная", config::Autonomy::Active),
                ] {
                    AppendMenuW(autonomy, MF_STRING, id as usize, win::wide(label).as_ptr());
                    if self.config.settings.bloom_autonomy == value {
                        selected = id;
                    }
                }
                CheckMenuRadioItem(
                    autonomy,
                    AUTONOMY_OFF,
                    AUTONOMY_ACTIVE,
                    selected,
                    MF_BYCOMMAND,
                );
                if AppendMenuW(
                    menu,
                    MF_POPUP | MF_STRING,
                    autonomy as usize,
                    win::wide("Самостоятельность Bloom").as_ptr(),
                ) == 0
                {
                    DestroyMenu(autonomy);
                }
            }
            let habits = CreatePopupMenu();
            if !habits.is_null() {
                AppendMenuW(
                    habits,
                    MF_STRING
                        | if self.config.settings.bloom_adaptation_disabled {
                            MF_UNCHECKED
                        } else {
                            MF_CHECKED
                        },
                    BLOOM_ADAPTATION as usize,
                    win::wide("Адаптация").as_ptr(),
                );
                AppendMenuW(
                    habits,
                    MF_STRING,
                    BLOOM_RESET_HABITS as usize,
                    win::wide("Сбросить привычки…").as_ptr(),
                );
                if AppendMenuW(
                    menu,
                    MF_POPUP | MF_STRING,
                    habits as usize,
                    win::wide("Привычки Bloom").as_ptr(),
                ) == 0
                {
                    DestroyMenu(habits);
                }
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            entry(panel::EDITOR, "Редактор текста", false);
            entry(panel::FILES, "Файлы для Iris", false);
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            entry(CLOCK, "Виджет «Часы»", self.config.settings.clock_visible);
            entry(
                CALENDAR,
                "Виджет «Календарь»",
                self.config.settings.calendar_visible,
            );
            entry(
                MEMORY,
                "Виджет «Оперативная память»",
                self.config.settings.memory_visible,
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            entry(STAND, "Встать", false);
            entry(SIT, "Сесть", false);
            entry(LIE, "Лечь", false);
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            entry(
                STARTUP,
                "Автозапуск Iris Tiny",
                config::has_autostart(&self.config.exe),
            );
            entry(SELECT_IRIS, "Выбрать Iris.exe…", false);
            entry(QUIT, "Выйти из Iris Tiny", false);
            let position = win::cursor();
            SetForegroundWindow(self.hwnd);
            let action = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                position.x,
                position.y,
                0,
                self.hwnd,
                null(),
            );
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            action
        };
        if !previous.is_null() && unsafe { GetForegroundWindow() } == self.hwnd {
            unsafe {
                SetForegroundWindow(previous);
            }
        }
        self.command(action as u32)
    }

    fn handle(&mut self, msg: &MSG) -> bool {
        let result = match msg.message {
            crate::bloom::test_panel::EVENT => {
                self.bloom.test_action(msg.wParam);
                self.bloom_tick()
            }
            WM_HOTKEY if msg.wParam == SUMMON as usize => self.summon(),
            SHOW => self.summon(),
            FIT => {
                self.dismiss_tools();
                Ok(())
            }
            MATERIAL => {
                self.motion = win::motion_enabled();
                self.panel.refresh_material();
                if let Some(widget) = &mut self.clock {
                    widget.refresh_material();
                }
                if let Some(widget) = &mut self.calendar {
                    widget.refresh_material();
                }
                if let Some(widget) = &mut self.memory {
                    widget.refresh_material();
                }
                self.bloom_tick()
            }
            TRAY_MENU => self.tray_menu(),
            WM_TIMER if msg.wParam == CHECK => {
                self.check_tools();
                Ok(())
            }
            panel::COMMAND if (quick::FIRST..=quick::CLIPBOARD).contains(&(msg.wParam as u32)) => {
                self.run_quick(msg.wParam as u32);
                Ok(())
            }
            panel::COMMAND => self.command(msg.wParam as u32),
            EXIT => self.command(QUIT),
            ATTACH_AVATAR => self
                .bloom
                .desktop(true, self.config.settings.avatar_position)
                .and_then(|_| {
                    self.desktop_visible = true;
                    self.bloom_tick()
                }),
            DETACH_AVATAR => {
                if self.hosted_by_iris {
                    unsafe { PostQuitMessage(0) };
                }
                Ok(())
            }
            widget::HIDE => widget::Kind::from_id(msg.wParam)
                .filter(|kind| self.widget_visible(*kind))
                .map_or(Ok(()), |kind| self.toggle_widget(kind)),
            widget::MOVED => {
                if let Some(kind) = widget::Kind::from_id(msg.wParam) {
                    let position = match kind {
                        widget::Kind::Clock => self.clock.as_ref().map(widget::Widget::position),
                        widget::Kind::Calendar => {
                            self.calendar.as_ref().map(widget::Widget::position)
                        }
                        widget::Kind::Memory => self.memory.as_ref().map(widget::Widget::position),
                    };
                    match kind {
                        widget::Kind::Clock => self.config.settings.clock_position = position,
                        widget::Kind::Calendar => self.config.settings.calendar_position = position,
                        widget::Kind::Memory => self.config.settings.memory_position = position,
                    }
                }
                self.config.save()
            }
            widget::REFRESH => {
                match widget::Kind::from_id(msg.wParam) {
                    Some(widget::Kind::Clock) => {
                        if let Some(widget) = &mut self.clock {
                            widget.refresh_material();
                        }
                    }
                    Some(widget::Kind::Calendar) => {
                        if let Some(widget) = &mut self.calendar {
                            widget.refresh_material();
                        }
                    }
                    Some(widget::Kind::Memory) => {
                        if let Some(widget) = &mut self.memory {
                            widget.refresh_material();
                        }
                    }
                    None => {}
                }
                Ok(())
            }
            _ => return false,
        };
        if let Err(error) = result {
            win::report(self.hwnd, error.to_string());
        }
        true
    }
}

impl Drop for App {
    fn drop(&mut self) {
        unsafe {
            if self.shortcut {
                UnregisterHotKey(self.hwnd, SUMMON as i32);
            }
        }
    }
}

struct Tray {
    data: NOTIFYICONDATAW,
    owned_icon: bool,
}

impl Tray {
    fn new(hwnd: HWND, icon: PathBuf) -> io::Result<Self> {
        let loaded = unsafe {
            LoadImageW(
                null_mut(),
                win::wide(icon).as_ptr(),
                IMAGE_ICON,
                0,
                0,
                LR_LOADFROMFILE | LR_DEFAULTSIZE,
            )
        };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: if loaded.is_null() {
                unsafe { LoadIconW(null_mut(), IDI_APPLICATION) }
            } else {
                loaded
            },
            ..Default::default()
        };
        let tip = win::wide("Iris Tiny");
        data.szTip[..tip.len()].copy_from_slice(&tip);
        let tray = Self {
            data,
            owned_icon: !loaded.is_null(),
        };
        tray.add()?;
        Ok(tray)
    }

    fn add(&self) -> io::Result<()> {
        if unsafe { Shell_NotifyIconW(NIM_ADD, &self.data) } == 0 {
            return Err(io::Error::other(
                "Значок Iris Tiny недоступен в области уведомлений",
            ));
        }
        Ok(())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.data);
            if self.owned_icon {
                DestroyIcon(self.data.hIcon);
            }
        }
    }
}

unsafe extern "system" fn avatar_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == TRAY {
        // Shell notifications can arrive through SendMessage as well as the queue.
        // Open the menu on the next loop iteration to avoid reentering the app.
        if matches!(l as u32, WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU) {
            unsafe { PostMessageW(hwnd, TRAY_MENU, 0, 0) };
        }
        return 0;
    }
    if message == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as LRESULT;
    }
    let forwarded = match message {
        WM_CLOSE => EXIT,
        WM_DPICHANGED | WM_DISPLAYCHANGE => FIT,
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOMPOSITIONCHANGED => MATERIAL,
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    };
    unsafe { PostMessageW(hwnd, forwarded, 0, 0) };
    if message == WM_SETTINGCHANGE {
        unsafe { PostMessageW(hwnd, FIT, 0, 0) };
    }
    0
}
