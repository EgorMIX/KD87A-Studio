mod access;
mod board;
mod music;
mod preview;
mod profile;
use preview::View;
mod update;
mod usb;
use anyhow::{Context, Result};
use gtk::{
    gio, glib,
    prelude::*,
    Align, Application, ApplicationWindow, Box as Row, Button, DropDown, Label,
    Orientation::{Horizontal as H, Vertical as V},
};
use profile::*;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
const PAGES: [(&str, &str); 4] = [
    ("Клавиши", "input-keyboard-symbolic"),
    ("Подсветка", "weather-clear-symbolic"),
    ("Макросы", "media-playlist-repeat-symbolic"),
    ("Экран", "video-display-symbolic"),
];
fn col(gap: i32) -> Row {
    Row::new(V, gap)
}
fn row(gap: i32) -> Row {
    let b = Row::new(H, gap);
    b.set_valign(Align::Center);
    b
}
fn label(text: &str, class: &str) -> Label {
    let l = Label::new(Some(text));
    l.set_xalign(0.);
    l.add_css_class(class);
    l
}
fn btn(text: &str, cb: impl Fn() + 'static) -> Button {
    let b = Button::with_label(text);
    b.connect_clicked(move |_| cb());
    b
}
fn combo<'a>(items: impl IntoIterator<Item = &'a str>, index: u32) -> DropDown {
    let list: Vec<_> = items.into_iter().collect();
    let c = DropDown::from_strings(&list);
    c.set_selected(index);
    c.set_enable_search(list.len() > 15);
    c
}

fn card() -> Row {
    let b = col(14);
    b.add_css_class("card");
    b
}
fn spacer() -> Row {
    let r = row(0);
    r.set_hexpand(true);
    r
}
fn screen_preview(data: &[u8]) -> gtk::Picture {
    use gtk::gdk::{MemoryFormat, MemoryTexture};
    let count = data[0] as usize;
    let mut textures = Vec::with_capacity(count);
    let mut ends = Vec::with_capacity(count);
    let mut duration = 0i64;
    for (index, frame) in data[256..]
        .as_chunks::<{ 240 * 135 * 2 }>()
        .0
        .iter()
        .take(count)
        .enumerate()
    {
        let mut rgb = Vec::with_capacity(240 * 135 * 3);
        for pair in frame.as_chunks::<2>().0 {
            let pixel = u16::from_le_bytes([pair[0], pair[1]]);
            let r = (pixel >> 11) as u8;
            let g = ((pixel >> 5) & 63) as u8;
            let b = (pixel & 31) as u8;
            rgb.extend([r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]);
        }
        textures.push(MemoryTexture::new(
            240,
            135,
            MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(rgb),
            240 * 3,
        ));
        duration += i64::from(data[index + 1]) * 2000;
        ends.push(duration);
    }
    let picture = gtk::Picture::for_paintable(&textures[0]);
    picture.set_halign(Align::Center);
    picture.set_size_request(320, 180);
    picture.set_content_fit(gtk::ContentFit::Contain);
    if count > 1 {
        let start = Cell::new(None);
        let current = Cell::new(0);
        picture.add_tick_callback(move |picture, clock| {
            let now = clock.frame_time();
            let origin = start.get().unwrap_or(now);
            start.set(Some(origin));
            let position = (now - origin) % duration;
            let index = ends.partition_point(|&end| end <= position);
            if current.replace(index) != index {
                picture.set_paintable(Some(&textures[index]));
            }
            glib::ControlFlow::Continue
        });
    }
    picture
}
struct Editor {
    model: String,
    p: Profile,
    key: u8,
    layer: bool,
    page: usize,
    macro_id: u8,
    screen_slot: u8,
    image: Option<(PathBuf, Arc<Vec<u8>>)>,
    preparing_image: bool,
    autosave_blocked: bool,
    device: Option<usb::Device>,
}
struct App {
    w: ApplicationWindow,
    body: Row,
    title: Label,
    status: Label,
    connection: Button,
    nav: Vec<Button>,
    layouts: BTreeMap<String, Vec<Key>>,
    ed: RefCell<Editor>,
    busy: Cell<bool>,
    io: Arc<Mutex<()>>,
    view: Cell<View>,
    source: RefCell<Option<DropDown>>,
    live: RefCell<Map<String>>,
    generation: Cell<u64>,
    epoch: Instant,
    hit: Cell<Option<(u8, f64)>>,
    cancel: RefCell<Option<Arc<AtomicBool>>>,
}
enum Event {
    Progress(String),
    MusicFrame(Map<String>),
    End(Result<Option<Map<String>>>),
}
type A = Rc<App>;
fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("KD87A Studio {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--probe" || a == "--list") {
        let result = (|| -> Result<()> {
            let ds = usb::devices()?;
            anyhow::ensure!(!ds.is_empty(), "Устройства не найдены");
            for d in ds {
                println!("{}  {}  {:?}", d.name, d.ctrl.display(), d.bulk);
                if args.contains(&"--probe".into()) {
                    usb::Session::open(&d)?.probe()?;
                    println!("START подтверждён")
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("{e:#}");
            if let Some(denied) = e.downcast_ref::<access::AccessDenied>() {
                eprintln!(
                    "Выполните в терминале:\n{}\nЗатем повторите проверку.",
                    denied.command()
                )
            }
            std::process::exit(1)
        }
        return;
    }
    let app = Application::builder()
        .application_id("io.darkproject.KD87AStudio")
        .build();
    app.connect_activate(build);
    app.run();
}
fn build(app: &Application) {
    if let Some(w) = app.active_window() {
        w.present();
        return;
    }
    gio::resources_register_include!("icons.gresource").expect("application icon");
    let icons = gtk::IconTheme::for_display(&gtk::gdk::Display::default().unwrap());
    icons.add_resource_path("/io/darkproject/KD87AStudio/icons");
    let css = gtk::CssProvider::new();
    css.load_from_data(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let w = ApplicationWindow::builder()
        .application(app)
        .title("KD87A Studio")
        .icon_name("io.darkproject.KD87AStudio")
        .default_width(1120)
        .default_height(760)
        .build();
    let shell = Row::new(H, 0);
    let rail = col(5);
    rail.add_css_class("rail");
    rail.set_width_request(184);
    let brand = row(10);
    let mark = gtk::Image::from_icon_name("io.darkproject.KD87AStudio");
    mark.set_pixel_size(36);
    brand.append(&mark);
    brand.append(&label("KD87A Studio", "brand"));
    rail.append(&brand);
    let sub = label("УСТРОЙСТВО", "eyebrow");
    sub.set_margin_top(32);
    rail.append(&sub);
    let model = combo(["KD87A", "Нампад", "Нампад · B"], 0);
    rail.append(&model);
    let navlab = label("НАСТРОЙКИ", "eyebrow");
    navlab.set_margin_top(28);
    rail.append(&navlab);
    let mut nav = vec![];
    for (name, icon) in PAGES {
        let b = Button::new();
        let r = row(12);
        let i = gtk::Image::from_icon_name(icon);
        i.set_pixel_size(17);
        r.append(&i);
        r.append(&label(name, "navtext"));
        b.set_child(Some(&r));
        b.add_css_class("nav");
        rail.append(&b);
        nav.push(b)
    }
    let grow = col(0);
    grow.set_vexpand(true);
    rail.append(&grow);
    let profilelab = label("ПРОФИЛЬ", "eyebrow");
    rail.append(&profilelab);
    let import = Button::with_label("Импортировать…");
    let export = Button::with_label("Экспортировать…");
    for b in [&import, &export] {
        b.add_css_class("nav");
        rail.append(b)
    }
    let updates = Button::with_label("Обновления");
    updates.add_css_class("nav");
    updates.set_tooltip_text(Some(concat!(
        "Проверить обновления · v",
        env!("CARGO_PKG_VERSION")
    )));
    rail.append(&updates);
    let main = col(19);
    main.add_css_class("main");
    main.set_hexpand(true);
    let head = row(10);
    let name = label("DARK PROJECT   /   KD87A", "eyebrow");
    head.append(&name);
    head.append(&spacer());
    let connection = Button::with_label("Подключить USB");
    connection.add_css_class("usb");
    head.append(&connection);
    main.append(&head);
    let title = label("Клавиши", "title");
    main.append(&title);
    let body = col(16);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&body)
        .build();
    main.append(&scroll);
    let status = label("Локальный профиль · устройство не подключено", "status");
    status.set_wrap(true);
    main.append(&status);
    shell.append(&rail);
    shell.append(&main);
    w.set_child(Some(&shell));
    let layouts = layouts();
    let key = layouts["kb"][0].slot;
    let ed = Editor {
        model: "kb".into(),
        p: Default::default(),
        key,
        layer: false,
        page: 1,
        macro_id: 0,
        screen_slot: 1,
        image: None,
        preparing_image: false,
        autosave_blocked: false,
        device: None,
    };
    let a = Rc::new(App {
        w,
        body,
        title,
        status,
        connection,
        nav,
        layouts,
        ed: RefCell::new(ed),
        busy: Cell::new(false),
        io: Default::default(),
        view: Cell::new(View::Effect),
        source: Default::default(),
        live: Default::default(),
        generation: Cell::new(0),
        epoch: Instant::now(),
        hit: Cell::new(None),
        cancel: Default::default(),
    });
    a.load("kb");
    for (n, b) in a.nav.iter().enumerate() {
        let a = a.clone();
        b.connect_clicked(move |_| {
            a.ed.borrow_mut().page = n;
            a.render()
        });
    }
    {
        let a = a.clone();
        model.connect_selected_notify(move |c| {
            let m = ["kb", "pad", "padB"][c.selected() as usize];
            a.load(m);
            name.set_text(if m == "kb" {
                "DARK PROJECT   /   KD87A"
            } else {
                "DARK PROJECT   /   NUMPAD"
            });
            a.render()
        });
    }
    {
        let a = a.clone();
        import.connect_clicked(move |_| {
            let a2 = a.clone();
            a.file(false, "Импорт профиля", "*.json", move |f| {
                let mut e = a2.ed.borrow_mut();
                match read(&f, &e.model) {
                    Ok(p) => {
                        e.p = p;
                        drop(e);
                        a2.persist();
                        a2.render()
                    }
                    Err(err) => a2.error(err),
                }
            })
        });
    }
    {
        let a = a.clone();
        export.connect_clicked(move |_| {
            let a2 = a.clone();
            a.file(true, "Экспорт профиля", "*.json", move |f| {
                let e = a2.ed.borrow();
                match save(&f, &e.model, &e.p) {
                    Ok(()) => a2.msg("Профиль экспортирован"),
                    Err(err) => a2.error(err),
                }
            })
        });
    }
    {
        let a = a.clone();
        a.connection.clone().connect_clicked(move |_| a.connect());
    }
    {
        let a = a.clone();
        a.w.clone().connect_close_request(move |_| {
            if a.busy.get() {
                if let Some(c) = a.cancel.borrow().as_ref() {
                    c.store(true, Ordering::Relaxed)
                }
                a.msg("Завершите текущую передачу перед закрытием");
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    a.render();
    a.w.present();
    a.monitor();
    update::setup(&a.w, &updates);
    if !a.ed.borrow().autosave_blocked
        && usb::devices().is_ok_and(|ds| ds.iter().filter(|d| d.model == "kb").count() == 1)
    {
        a.connect();
    }
}
impl App {
    fn msg(&self, s: &str) {
        self.status.set_text(s);
        self.status.remove_css_class("error")
    }
    fn error(&self, e: impl std::fmt::Display) {
        self.status.set_text(&format!("{e:#}"));
        self.status.add_css_class("error")
    }
    fn load(&self, m: &str) {
        self.clear_live();
        self.view.set(View::Effect);
        self.hit.set(None);
        let path = path(m);
        let (p, blocked) = match read(&path, m) {
            Ok(profile) => (profile, false),
            Err(err)
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                (Profile::default(), false)
            }
            Err(err) => {
                self.error(format!(
                    "Ошибка профиля: {err}. Автосохранение отключено. Используйте экспорт."
                ));
                (Profile::default(), true)
            }
        };
        let mut e = self.ed.borrow_mut();
        e.autosave_blocked = blocked;
        e.model = m.into();
        e.p = p;
        e.device = None;
        e.key = self.layouts[m][0].slot;
        e.layer = false;
        if m != "kb" && e.page == 3 {
            e.page = 0
        }
        self.connection.set_label("Подключить USB");
        if !blocked {
            self.msg("Локальный профиль · устройство не подключено")
        }
    }
    fn persist(&self) {
        let e = self.ed.borrow();
        if e.autosave_blocked {
            self.error(
                "Исходный профиль не прочитан. Сохраните изменения через экспорт в другой файл.",
            );
            return;
        }
        match save(&path(&e.model), &e.model, &e.p) {
            Ok(_) => self.msg("Изменения сохранены в локальном профиле"),
            Err(err) => self.error(err),
        }
    }
    fn file(&self, save_mode: bool, title: &str, pattern: &str, cb: impl Fn(PathBuf) + 'static) {
        let d = gtk::FileDialog::builder().title(title).build();
        if save_mode {
            d.set_initial_name(Some(&format!("kd87a-{}.json", self.ed.borrow().model)))
        }
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(pattern));
        for pat in pattern.split('|') {
            filter.add_pattern(pat)
        }
        let list = gio::ListStore::new::<gtk::FileFilter>();
        list.append(&filter);
        d.set_filters(Some(&list));
        let handle = move |result: std::result::Result<gio::File, glib::Error>| {
            if let Ok(file) = result {
                if let Some(path) = file.path() {
                    cb(path)
                }
            }
        };
        if save_mode {
            d.save(Some(&self.w), gio::Cancellable::NONE, handle)
        } else {
            d.open(Some(&self.w), gio::Cancellable::NONE, handle)
        }
    }

    fn connect(self: &A) {
        if self.ed.borrow().device.is_some() {
            self.clear_live();
            self.view.set(View::Effect);
            self.ed.borrow_mut().device = None;
            self.connection.set_label("Подключить USB");
            self.msg("Устройство отключено");
            self.render();
            return;
        }
        let m = self.ed.borrow().model.clone();
        let d = usb::devices().and_then(|list| {
            let mut matching = list.into_iter().filter(|d| d.model == m);
            let d = matching
                .next()
                .context("Устройство не найдено. Проверьте USB-кабель и выбранную модель.")?;
            anyhow::ensure!(
                matching.next().is_none(),
                "Подключите один экземпляр выбранной модели"
            );
            Ok(d)
        });
        match d {
            Ok(d) => {
                self.clear_live();
                self.view.set(View::Device);
                self.ed.borrow_mut().device = Some(d);
                self.job(
                    |s, _| {
                        s.probe()?;
                        Ok(None)
                    },
                    "USB · связь подтверждена",
                )
            }
            Err(e) => self.error(e),
        }
    }
    fn access_help(self: &A, denied: &access::AccessDenied) {
        let dialog = gtk::Window::builder()
            .title("Доступ к клавиатуре")
            .transient_for(&self.w)
            .modal(true)
            .default_width(650)
            .build();
        let panel = col(14);
        panel.set_margin_start(22);
        panel.set_margin_end(22);
        panel.set_margin_top(22);
        panel.set_margin_bottom(22);
        panel.append(&label("Разрешите управление по USB", "section"));
        let help = if access::installed() {
            "Правило уже установлено. Выполните команду в терминале, чтобы применить его к подключённому устройству."
        } else {
            "Выполните команду в терминале, чтобы установить правило и применить его к подключённому устройству."
        };
        let explanation = label(&format!("{denied}. {help}"), "muted");
        explanation.set_wrap(true);
        panel.append(&explanation);
        let command = denied.command();
        let view = gtk::TextView::new();
        view.set_monospace(true);
        view.set_editable(false);
        view.set_wrap_mode(gtk::WrapMode::Char);
        view.buffer().set_text(&command);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .min_content_height(90)
            .max_content_height(190)
            .propagate_natural_height(true)
            .build();
        panel.append(&scroll);
        let next = label(
            "После выполнения команды нажмите «Проверить снова». Если устройство было отсоединено, подключите его вновь.",
            "muted",
        );
        next.set_wrap(true);
        panel.append(&next);
        let buttons = row(9);
        let copy = Button::with_label("Скопировать команду");
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&command);
            b.set_label("Скопировано")
        });
        buttons.append(&copy);
        buttons.append(&spacer());
        let retry = Button::with_label("Проверить снова");
        retry.add_css_class("accent");
        let a = self.clone();
        let win = dialog.downgrade();
        retry.connect_clicked(move |_| {
            if let Some(w) = win.upgrade() {
                w.close()
            }
            a.connect()
        });
        buttons.append(&retry);
        panel.append(&buttons);
        dialog.set_child(Some(&panel));
        dialog.present();
    }
    fn job(
        self: &A,
        op: impl FnOnce(&usb::Session, &mpsc::Sender<Event>) -> Result<Option<Map<String>>>
            + Send
            + 'static,
        done: &'static str,
    ) {
        if self.busy.get() {
            return;
        }
        let Some(d) = self.ed.borrow().device.clone() else {
            self.error("Сначала подключите устройство");
            return;
        };
        self.clear_live();
        self.busy.set(true);
        self.w.child().unwrap().set_sensitive(false);
        self.msg("Обмен с устройством…");
        let (tx, rx) = mpsc::channel();
        let io = self.io.clone();
        std::thread::spawn(move || {
            let _guard = io.lock().unwrap_or_else(|e| e.into_inner());
            let r = usb::Session::open(&d).and_then(|s| op(&s, &tx));
            let _ = tx.send(Event::End(r));
        });
        let a = self.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || {
            let event = match rx.try_recv() {
                Ok(first) => rx.try_iter().last().unwrap_or(first),
                Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(_) => Event::End(Err(anyhow::anyhow!("Поток USB завершился"))),
            };
            match event {
                Event::MusicFrame(colors) => {
                    a.live.replace(colors);
                    glib::ControlFlow::Continue
                }
                Event::Progress(s) => {
                    a.msg(&s);
                    glib::ControlFlow::Continue
                }
                Event::End(r) => {
                    a.busy.set(false);
                    a.cancel.borrow_mut().take();
                    a.w.child().unwrap().set_sensitive(true);
                    match r {
                        Ok(colors) => {
                            if let Some(colors) = colors {
                                a.offer_snapshot(colors);
                            }
                            a.connection.set_label("Отключить USB");
                            a.msg(done)
                        }
                        Err(e) => {
                            a.clear_live();
                            a.view.set(View::Effect);
                            a.ed.borrow_mut().device = None;
                            a.connection.set_label("Подключить USB");
                            if let Some(denied) = e.downcast_ref::<access::AccessDenied>() {
                                a.error(denied);
                                a.access_help(denied);
                            } else {
                                a.error(e)
                            }
                        }
                    }
                    a.render();
                    glib::ControlFlow::Break
                }
            }
        });
    }
    fn offer_snapshot(self: &A, colors: Map<String>) {
        let dialog = gtk::AlertDialog::builder()
            .message("Заменить локальную палитру снимком подсветки?")
            .detail("Снимок содержит один кадр текущего эффекта с поправкой яркости клавиатуры. Сохранение заменит все цвета в профиле.")
            .buttons(["Отмена", "Заменить палитру"])
            .cancel_button(0)
            .default_button(0)
            .build();
        let app = self.clone();
        dialog.choose(Some(&self.w), gio::Cancellable::NONE, move |result| {
            if matches!(result, Ok(1)) {
                app.ed.borrow_mut().p.colors = colors;
                app.show_view(View::Palette);
                app.persist();
                app.render();
            }
        });
    }
    fn apply(
        self: &A,
        r: &Row,
        text: &str,
        replace: Option<&'static str>,
        op: impl Fn(&A) + 'static,
    ) {
        let a = self.clone();
        let op = Rc::new(op);
        let b = btn(text, move || {
            if let Some(section) = replace {
                let dialog = gtk::AlertDialog::builder()
                    .message(format!("Заменить {section} в устройстве?"))
                    .detail("Будет записан весь раздел из открытого профиля.")
                    .buttons(["Отмена", "Записать"])
                    .cancel_button(0)
                    .default_button(0)
                    .build();
                let app = a.clone();
                let op = op.clone();
                dialog.choose(Some(&a.w), gio::Cancellable::NONE, move |r| {
                    if matches!(r, Ok(1)) {
                        op(&app)
                    }
                });
            } else {
                op(&a)
            }
        });
        b.add_css_class("accent");
        b.set_sensitive(self.ed.borrow().device.is_some());
        if !b.is_sensitive() {
            b.set_tooltip_text(Some("Подключите устройство по USB"))
        }
        r.append(&b)
    }
    fn render(self: &A) {
        self.source.borrow_mut().take();
        while let Some(w) = self.body.first_child() {
            self.body.remove(&w)
        }
        let (page, pad) = {
            let e = self.ed.borrow();
            (e.page, e.model != "kb")
        };
        self.title.set_text(PAGES[page].0);
        for (i, b) in self.nav.iter().enumerate() {
            if i == page {
                b.add_css_class("selected")
            } else {
                b.remove_css_class("selected")
            }
            b.set_sensitive(i != 3 || !pad)
        }
        match page {
            0 => self.key_page(),
            1 => self.rgb_page(),
            2 => self.macro_page(),
            _ => self.screen_page(),
        }
    }
    fn board(self: &A) {
        let header = row(10);
        let names = if self.ed.borrow().device.is_some() {
            vec![
                "Предпросмотр эффекта",
                "Предпросмотр палитры",
                "С устройства · USB",
            ]
        } else {
            vec!["Предпросмотр эффекта", "Предпросмотр палитры"]
        };
        let source = combo(names, self.view.get() as u32);
        source.set_tooltip_text(Some(
            "Локальная модель эффекта или измеренные цвета светодиодов",
        ));
        header.append(&label("Подсветка клавиш", "section"));
        header.append(&spacer());
        header.append(&source);
        self.body.append(&header);
        let a = self.clone();
        source.connect_selected_notify(move |c| {
            a.view.set(match c.selected() {
                1 => View::Palette,
                2 => View::Device,
                _ => View::Effect,
            })
        });
        self.source.replace(Some(source));
        let e = self.ed.borrow();
        let keys = self.layouts[&e.model].clone();
        let s = board::Surface {
            keys,
            selected: e.key,
            pad: e.model != "kb",
            colors: Map::new(),
            illuminated: true,
            mapped: if e.layer { &e.p.function } else { &e.p.base }
                .iter()
                .filter(|(_, v)| **v != [0; 4])
                .map(|(n, _)| *n)
                .collect(),
        };
        let a = self.clone();
        let surface = Rc::new(RefCell::new(s));
        let b = board::widget(surface.clone(), move |k| {
            a.hit.set(Some((k, a.epoch.elapsed().as_secs_f64())));
            a.ed.borrow_mut().key = k;
            a.render()
        });
        let weak = Rc::downgrade(self);
        let last = Cell::new(None);
        b.add_tick_callback(move |area, clock| {
            let Some(a) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            if last.get().is_some_and(|t| now - t < 33000) {
                return glib::ControlFlow::Continue;
            }
            last.set(Some(now));
            let e = a.ed.borrow();
            let mut s = surface.borrow_mut();
            let colors = match a.view.get() {
                View::Effect => preview::frame(
                    &s.keys,
                    &e.p.rgb,
                    a.epoch.elapsed().as_secs_f64(),
                    a.hit.get(),
                ),
                View::Palette => e.p.colors.clone(),
                View::Device => a.live.borrow().clone(),
            };
            if s.colors != colors {
                s.colors = colors;
                area.queue_draw()
            }
            glib::ControlFlow::Continue
        });
        self.body.append(&b)
    }
    fn show_view(&self, view: View) {
        self.view.set(view);
        if let Some(menu) = self.source.borrow().as_ref() {
            menu.set_selected(view as u32)
        }
    }
    fn clear_live(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.live.borrow_mut().clear();
    }
    fn monitor(self: &A) {
        let weak = Rc::downgrade(self);
        let (tx, rx) = mpsc::channel::<(u64, Result<Map<String>>)>();
        let mut pending = false;
        glib::timeout_add_local(Duration::from_millis(165), move || {
            let Some(a) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if let Ok((generation, result)) = rx.try_recv() {
                pending = false;
                if generation == a.generation.get() {
                    match result {
                        Ok(frame) => {
                            a.live.replace(frame);
                        }
                        Err(err) => {
                            a.clear_live();
                            a.ed.borrow_mut().device = None;
                            a.view.set(View::Effect);
                            a.connection.set_label("Подключить USB");
                            a.error(err);
                            a.render();
                        }
                    }
                }
            }
            if !pending
                && !a.busy.get()
                && a.view.get() == View::Device
                && a.w.is_visible()
                && a.ed.borrow().page <= 1
            {
                if let Some(device) = a.ed.borrow().device.clone() {
                    let tx = tx.clone();
                    let io = a.io.clone();
                    let generation = a.generation.get();
                    pending = true;
                    std::thread::spawn(move || {
                        let _guard = io.lock().unwrap_or_else(|e| e.into_inner());
                        let result = usb::Session::open(&device).and_then(|s| s.led_frame());
                        let _ = tx.send((generation, result));
                    });
                }
            }
            glib::ControlFlow::Continue
        });
    }
    fn targets(&self) -> BTreeMap<u8, String> {
        let mut map = BTreeMap::new();
        for k in self.layouts["kb"].iter().chain(&self.layouts["pad"]) {
            if k.label != "Fn" {
                let prefix = if (83..=99).contains(&k.code) {
                    "Num "
                } else {
                    ""
                };
                map.insert(k.code, format!("{prefix}{}", board::legend(&k.label)));
            }
        }
        map
    }
    fn key_page(self: &A) {
        let head = row(8);
        head.append(&label("Раскладка", "section"));
        head.append(&spacer());
        let e = self.ed.borrow();
        let c = combo(["Основной слой", "Слой Fn"], e.layer as u32);
        head.append(&c);
        self.body.append(&head);
        self.board();
        let key = self.layouts[&e.model]
            .iter()
            .find(|k| k.slot == e.key)
            .unwrap();
        let locked = key.label == "Fn" || (e.layer && key.locked);
        let assignment = *(if e.layer { &e.p.function } else { &e.p.base })
            .get(&e.key)
            .unwrap_or(&[0; 4]);
        let card = card();
        let r = row(12);
        let glyph = label(board::legend(&key.label), "keybadge");
        r.append(&glyph);
        let names = col(3);
        names.append(&label("Выбранная клавиша", "muted"));
        names.append(&label(
            if locked {
                "Аппаратная функция"
            } else {
                "Назначение клавиши"
            },
            "section",
        ));
        r.append(&names);
        r.append(&spacer());
        self.apply(
            &r,
            "Записать слой",
            Some("выбранный слой"),
            |a| {
                let e = a.ed.borrow();
                let layer = e.layer;
                let map = if layer {
                    e.p.function.clone()
                } else {
                    e.p.base.clone()
                };
                drop(e);
                a.job(
                    move |s, _| {
                        s.keys(&map, layer)?;
                        Ok(None)
                    },
                    "Слой записан",
                )
            },
        );
        card.append(&r);
        let mut options = vec![
            ("По умолчанию".to_string(), [0; 4]),
            ("Отключить клавишу".into(), [5, 3, 0, 0]),
        ];
        for (code, n) in self.targets() {
            options.push((
                n,
                if (224..=231).contains(&code) {
                    [2, 1 << (code - 224), 0, 0]
                } else {
                    [2, 0, code, 0]
                },
            ))
        }
        for (n, id) in [
            ("Громче", 233),
            ("Тише", 234),
            ("Без звука", 226),
            ("Пуск / пауза", 205),
        ] {
            options.push((n.into(), [3, id, 0, 0]))
        }
        for id in 0..100 {
            options.push((format!("Макрос {}", id + 1), [6, id, 0, 0]))
        }
        let mut base = assignment;
        if base[0] == 2 && base[2] != 0 {
            base[1] = 0
        }
        let index = options.iter().position(|(_, a)| *a == base).unwrap_or(0);
        let actions = combo(options.iter().map(|(s, _)| s.as_str()), index as u32);
        let mods = if assignment[0] == 2 && assignment[2] != 0 {
            assignment[1]
        } else {
            0
        };
        let mut modifiers = vec![
            ("Без модификатора".to_owned(), 0),
            ("Ctrl".into(), 1),
            ("Shift".into(), 2),
            ("Alt".into(), 4),
            ("Super".into(), 8),
            ("Ctrl + Shift".into(), 3),
            ("Ctrl + Alt".into(), 5),
        ];
        if !modifiers.iter().any(|(_, m)| *m == mods) {
            modifiers.push((format!("Маска {mods:#04x}"), mods))
        }
        let modsel = combo(
            modifiers.iter().map(|(s, _)| s.as_str()),
            modifiers.iter().position(|(_, m)| *m == mods).unwrap() as u32,
        );
        let fields = row(8);
        actions.set_hexpand(true);
        fields.append(&actions);
        fields.append(&modsel);
        let a = self.clone();
        let save = btn("Назначить", move || {
            let mut value = options[actions.selected() as usize].1;
            if value[0] == 2 {
                value[1] |= modifiers[modsel.selected() as usize].1
            }
            let mut e = a.ed.borrow_mut();
            let k = e.key;
            let m = if e.layer {
                &mut e.p.function
            } else {
                &mut e.p.base
            };
            m.insert(k, value);
            drop(e);
            a.persist();
            a.render()
        });
        fields.append(&save);
        fields.set_sensitive(!locked);
        card.append(&fields);
        self.body.append(&card);
        drop(e);
        let a = self.clone();
        c.connect_selected_notify(move |c| {
            a.ed.borrow_mut().layer = c.selected() == 1;
            a.render()
        });
    }
    fn color_button(self: &A, hex: &str, for_key: bool) -> gtk::ColorDialogButton {
        let dialog = gtk::ColorDialog::builder()
            .with_alpha(false)
            .title("Выберите цвет")
            .build();
        let c = gtk::ColorDialogButton::new(Some(dialog));
        if let Ok(color) = gtk::gdk::RGBA::parse(hex) {
            c.set_rgba(&color)
        }
        let a = self.clone();
        c.connect_rgba_notify(move |b| {
            let col = b.rgba();
            let hex = format!(
                "#{:02x}{:02x}{:02x}",
                (col.red() * 255.).round() as u8,
                (col.green() * 255.).round() as u8,
                (col.blue() * 255.).round() as u8
            );
            let mut e = a.ed.borrow_mut();
            if for_key {
                let led = a.layouts[&e.model]
                    .iter()
                    .find(|k| k.slot == e.key)
                    .unwrap()
                    .led;
                e.p.colors.insert(led, hex);
            } else {
                e.p.rgb.color = hex
            }
            drop(e);
            a.show_view(if for_key { View::Palette } else { View::Effect });
            a.persist();
            if for_key {
                a.render()
            }
        });
        c
    }
    fn rgb_page(self: &A) {
        let e = self.ed.borrow();
        let rgb = e.p.rgb.clone();
        let key = self.layouts[&e.model]
            .iter()
            .find(|k| k.slot == e.key)
            .unwrap()
            .clone();
        let kc =
            e.p.colors
                .get(&key.led)
                .cloned()
                .unwrap_or("#000000".into());
        drop(e);
        let panel = card();
        let r = row(12);
        r.append(&label("Эффект подсветки", "section"));
        r.append(&spacer());
        self.apply(&r, "Применить эффект", None, |a| {
            let rgb = a.ed.borrow().p.rgb.clone();
            a.show_view(View::Device);
            a.job(
                move |s, _| {
                    s.lighting(&rgb)?;
                    Ok(None)
                },
                "Эффект применён",
            )
        });
        panel.append(&r);
        let r = row(10);
        let effects = combo(EFFECTS, rgb.effect as u32);
        effects.set_hexpand(true);
        r.append(&effects);
        r.append(&self.color_button(&rgb.color, false));
        let rainbow = gtk::CheckButton::with_label("Радуга");
        rainbow.set_active(rgb.rainbow);
        r.append(&rainbow);
        panel.append(&r);
        let a = self.clone();
        effects.connect_selected_notify(move |b| {
            a.ed.borrow_mut().p.rgb.effect = b.selected() as u8;
            a.show_view(View::Effect);
            a.persist()
        });
        let a = self.clone();
        rainbow.connect_toggled(move |b| {
            a.ed.borrow_mut().p.rgb.rainbow = b.is_active();
            a.show_view(View::Effect);
            a.persist()
        });
        let r = row(14);
        for (speed, name, val) in [
            (false, "Яркость", rgb.brightness),
            (true, "Скорость", rgb.speed),
        ] {
            r.append(&label(name, "muted"));
            let s = gtk::Scale::with_range(H, 0., 5., 1.);
            s.set_draw_value(true);
            s.set_hexpand(true);
            s.set_value(val.into());
            r.append(&s);
            let a = self.clone();
            s.connect_value_changed(move |b| {
                let mut e = a.ed.borrow_mut();
                if speed {
                    e.p.rgb.speed = b.value() as u8
                } else {
                    e.p.rgb.brightness = b.value() as u8
                }
                drop(e);
                a.show_view(View::Effect);
                a.persist()
            });
        }
        let dir = combo(["Влево", "Вправо", "Вверх", "Вниз"], rgb.direction.into());
        dir.set_tooltip_text(Some("Направление эффекта"));
        r.append(&dir);
        let a = self.clone();
        dir.connect_selected_notify(move |b| {
            a.ed.borrow_mut().p.rgb.direction = b.selected() as u8;
            a.show_view(View::Effect);
            a.persist()
        });
        panel.append(&r);
        self.body.append(&panel);
        self.board();
        let r = row(10);
        r.append(&label(
            &format!("Цвет · {}", board::legend(&key.label)),
            "section",
        ));
        r.append(&self.color_button(&kc, true));
        let a = self.clone();
        let fill = btn("Залить все", move || {
            let mut e = a.ed.borrow_mut();
            let color = e.p.rgb.color.clone();
            e.p.colors = a.layouts[&e.model]
                .iter()
                .map(|k| (k.led, color.clone()))
                .collect();
            drop(e);
            a.show_view(View::Palette);
            a.persist();
            a.render()
        });
        fill.set_tooltip_text(Some(
            "Заполнить палитру цветом из раздела «Эффект подсветки»",
        ));
        r.append(&fill);
        r.append(&spacer());
        self.apply(&r, "Снять кадр", None, |a| {
            a.job(
                |s, _| Ok(Some(s.led_frame()?)),
                "Снимок текущей подсветки получен",
            )
        });
        self.apply(
            &r,
            "Записать палитру",
            Some("палитру"),
            |a| {
                let colors = a.ed.borrow().p.colors.clone();
                a.show_view(View::Device);
                a.job(
                    move |s, _| {
                        s.palette(&colors)?;
                        Ok(None)
                    },
                    "Запись подтверждена · каналы светодиодов проверены",
                )
            },
        );
        self.body.append(&r);
        let r = row(12);
        r.append(&label("Музыкальная подсветка", "section"));
        r.append(&spacer());
        self.apply(&r, "Выбрать аудиофайл…", None, |a| {
            let a2 = a.clone();
            a.file(
                false,
                "Музыкальная подсветка",
                "*.mp3|*.wav|*.flac|*.ogg|*.m4a",
                move |path| a2.play(path),
            )
        });
        self.body.append(&r);
    }
    fn play(self: &A, path: PathBuf) {
        let e = self.ed.borrow();
        let keys = self.layouts[&e.model].clone();
        let rgb = e.p.rgb.color.clone();
        drop(e);
        let stop = Arc::new(AtomicBool::new(false));
        self.cancel.replace(Some(stop.clone()));
        let dialog = gtk::Window::builder()
            .transient_for(&self.w)
            .modal(true)
            .title("Музыкальная подсветка")
            .default_width(380)
            .build();
        let content = card();
        content.append(&label("Музыкальная подсветка", "section"));
        let title = label(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_ref(),
            "muted",
        );
        title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        content.append(&title);
        let surface = Rc::new(RefCell::new(board::Surface {
            keys: keys.clone(),
            pad: self.ed.borrow().model != "kb",
            illuminated: true,
            ..Default::default()
        }));
        let keyboard = board::widget(surface.clone(), |_| {});
        keyboard.set_size_request(620, 230);
        keyboard.set_cursor_from_name(None);
        keyboard.set_tooltip_text(None);
        let weak = Rc::downgrade(self);
        keyboard.add_tick_callback(move |widget, _| {
            let Some(a) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let colors = a.live.borrow();
            let mut surface = surface.borrow_mut();
            if surface.colors != *colors {
                surface.colors = colors.clone();
                widget.queue_draw()
            }
            glib::ControlFlow::Continue
        });
        content.append(&keyboard);
        let stop1 = stop.clone();
        content.append(&btn("Остановить", move || {
            stop1.store(true, Ordering::Relaxed)
        }));
        dialog.set_child(Some(&content));
        dialog.present();
        let stop2 = stop.clone();
        dialog.connect_close_request(move |_| {
            stop2.store(true, Ordering::Relaxed);
            glib::Propagation::Proceed
        });
        self.job(
            move |s, tx| {
                music::play(s, &path, &keys, color(&rgb)?, &stop, |frame| {
                    let colors = frame
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .take(keys.len())
                        .map(|c| (c[0], format!("#{:02x}{:02x}{:02x}", c[1], c[2], c[3])))
                        .collect();
                    let _ = tx.send(Event::MusicFrame(colors));
                })?;
                Ok(None)
            },
            "Воспроизведение завершено",
        );
        let a = self.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            if a.busy.get() {
                glib::ControlFlow::Continue
            } else {
                dialog.close();
                glib::ControlFlow::Break
            }
        });
    }
    fn macro_page(self: &A) {
        let e = self.ed.borrow();
        let id = e.macro_id;
        let taps = e.p.macros.get(&id).cloned().unwrap_or_default();
        drop(e);
        let names = self.targets();
        let panel = card();
        if let Err(err) = usb::bank(&self.ed.borrow().p.macros) {
            panel.append(&label(&err.to_string(), "error"));
        }
        let r = row(10);
        let slots = (1..=100).map(|i| format!("Макрос {i}")).collect::<Vec<_>>();
        let select = combo(slots.iter().map(String::as_str), id.into());
        r.append(&select);
        r.append(&spacer());
        self.apply(
            &r,
            "Записать банк",
            Some("банк макросов"),
            |a| {
                let m = a.ed.borrow().p.macros.clone();
                if let Err(err) = usb::bank(&m) {
                    a.error(err);
                    return;
                }
                a.job(
                    move |s, _| {
                        s.macros(&m)?;
                        Ok(None)
                    },
                    "Макросы записаны",
                )
            },
        );
        panel.append(&r);
        panel.append(&label("Последовательность", "section"));
        if taps.is_empty() {
            panel.append(&label(
                "Добавьте первое нажатие и паузу после него.",
                "muted",
            ))
        }
        for (i, t) in taps.iter().enumerate() {
            let r = row(10);
            r.append(&label(&format!("{:02}", i + 1), "eyebrow"));
            r.append(&label(&names[&t.code], "keybadge"));
            r.append(&label(&format!("пауза {} мс", t.ms), "muted"));
            r.append(&spacer());
            let a = self.clone();
            r.append(&btn("Удалить", move || {
                a.ed.borrow_mut().p.macros.get_mut(&id).unwrap().remove(i);
                a.persist();
                a.render()
            }));
            panel.append(&r)
        }
        let r = row(10);
        let codes = names.keys().copied().collect::<Vec<_>>();
        let c = combo(names.values().map(String::as_str), 0);
        r.append(&c);
        let pause = gtk::SpinButton::with_range(10., 65535., 10.);
        pause.set_value(50.);
        r.append(&pause);
        r.append(&label("мс", "muted"));
        let a = self.clone();
        r.append(&btn("Добавить нажатие", move || {
            let mut e = a.ed.borrow_mut();
            let mut next = e.p.macros.clone();
            next.entry(id).or_default().push(Tap {
                code: codes[c.selected() as usize],
                ms: pause.value_as_int() as u16,
            });
            if let Err(err) = usb::bank(&next) {
                a.error(err);
                return;
            }
            e.p.macros = next;
            drop(e);
            a.persist();
            a.render()
        }));
        panel.append(&r);
        self.body.append(&panel);
        let a = self.clone();
        select.connect_selected_notify(move |c| {
            a.ed.borrow_mut().macro_id = c.selected() as u8;
            a.render()
        });
    }
    fn screen_page(self: &A) {
        let e = self.ed.borrow();
        let image = e.image.clone();
        let e_preparing = e.preparing_image;
        let slot = e.screen_slot;
        drop(e);
        let p = card();
        let r = row(10);
        r.append(&label("Дисплей клавиатуры", "section"));
        r.append(&spacer());
        let select = combo(["Слот 1", "Слот 2"], (slot - 1).into());
        r.append(&select);
        p.append(&r);
        if e_preparing {
            p.append(&label("Подготовка предпросмотра…", "screenpreview"));
        } else if let Some((path, data)) = &image {
            p.append(&screen_preview(data));
            let l = label(
                &format!(
                    "{}  ·  240 × 135  ·  кадров: {}",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    data[0]
                ),
                "muted",
            );
            p.append(&l)
        } else {
            let l = label("240 × 135", "screenpreview");
            l.set_xalign(0.5);
            p.append(&l)
        }
        p.append(&label("PNG, JPEG и GIF автоматически подгоняются под экран. Для длинных GIF выбираются до 69 кадров.", "muted"));
        let r = row(8);
        let a = self.clone();
        let choose = btn("Выбрать изображение…", move || {
            let a2 = a.clone();
            a.file(
                false,
                "Изображение или анимация",
                "*.png|*.jpg|*.jpeg|*.gif|*.PNG|*.JPG|*.JPEG|*.GIF",
                move |path| {
                    a2.ed.borrow_mut().preparing_image = true;
                    a2.render();
                    let app = a2.clone();
                    let input = path.clone();
                    glib::spawn_future_local(async move {
                        let result = gio::spawn_blocking(move || usb::frames(&input)).await;
                        app.ed.borrow_mut().preparing_image = false;
                        match result {
                            Ok(Ok(data)) => {
                                app.ed.borrow_mut().image = Some((path, Arc::new(data)))
                            }
                            Ok(Err(err)) => {
                                app.error(format!("Не удалось открыть изображение: {err}"))
                            }
                            Err(_) => app.error("Ошибка подготовки изображения"),
                        }
                        app.render();
                    });
                },
            )
        });
        choose.set_sensitive(!e_preparing);
        r.append(&choose);
        r.append(&spacer());
        if let Some((_, data)) = image.filter(|_| !e_preparing) {
            self.apply(
                &r,
                "Загрузить на экран",
                Some("изображение в выбранном слоте"),
                move |a| {
                    let image = data.clone();
                    let slot = a.ed.borrow().screen_slot;
                    a.job(
                        move |s, tx| {
                            s.screen(slot, &image, |n| {
                                let _ =
                                    tx.send(Event::Progress(format!("Передача на экран · {n} %")));
                            })?;
                            Ok(None)
                        },
                        "Изображение записано",
                    )
                },
            )
        }
        p.append(&r);
        self.body.append(&p);
        let r = row(10);
        r.append(&label("Время компьютера", "section"));
        let clock = label("", "keybadge");
        let update = |label: &Label| {
            label.set_text(
                &chrono::Local::now()
                    .format("%d.%m.%Y  %H:%M:%S")
                    .to_string(),
            )
        };
        update(&clock);
        let weak_clock = clock.downgrade();
        glib::timeout_add_local(Duration::from_millis(250), move || {
            let Some(label) = weak_clock.upgrade() else {
                return glib::ControlFlow::Break;
            };
            update(&label);
            glib::ControlFlow::Continue
        });
        r.append(&clock);
        r.append(&spacer());
        self.apply(&r, "Отправить время", None, |a| {
            let slot = a.ed.borrow().screen_slot;
            a.job(
                move |s, _| {
                    s.clock(slot)?;
                    Ok(None)
                },
                "Время отправлено. Сверьте дату и ход секунд на дисплее с часами компьютера.",
            )
        });
        self.body.append(&r);
        self.body.append(&label(
            "Клавиатура не сообщает показания часов по USB. Для повтора нажмите «Отправить время».",
            "muted",
        ));
        let a = self.clone();
        select.connect_selected_notify(move |b| {
            a.ed.borrow_mut().screen_slot = b.selected() as u8 + 1
        });
    }
}

#[cfg(test)]
mod screen_preview_tests {
    use super::*;

    #[test]
    #[ignore = "requires a GTK display with a frame clock"]
    fn animated_picture_changes_texture() {
        gtk::init().unwrap();
        let mut data = vec![0; 256 + 2 * 240 * 135 * 2];
        data[..3].copy_from_slice(&[2, 50, 50]);
        data[256 + 240 * 135 * 2..].fill(255);
        let picture = screen_preview(&data);
        let initial = picture.paintable().unwrap();
        let window = gtk::Window::builder().child(&picture).build();
        window.present();
        let context = glib::MainContext::default();
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && picture.paintable().as_ref() == Some(&initial) {
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(5));
        }
        window.close();
        assert_ne!(picture.paintable().unwrap(), initial);
    }
}
