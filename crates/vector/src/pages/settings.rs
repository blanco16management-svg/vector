//! Settings, in seven short tabs.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use std::collections::BTreeSet;
use vector_core::engine::{activity, fps::Stats, host, maintenance, names, now, overlay::{self, Tone}};
use vector_core::settings::{self, Corner, Density, Engine, Schedule, Settings, Strength};
use vector_core::system::cleaner;

const TABS: [(Tab, &str); 7] = [(Tab::General, "General"), (Tab::Engine, "Engine"), (Tab::Playing, "While playing"), (Tab::Overlay, "Overlay"), (Tab::Maintenance, "Maintenance"), (Tab::Look, "Look and feel"), (Tab::About, "About")];
const SIZES: [u32; 4] = [90, 100, 110, 125];

impl Vector {
    /// A switch tied to one setting.
    fn toggle(&self, id: &'static str, title: &'static str, about: &'static str, get: fn(&mut Settings) -> &mut bool, cx: &mut Context<Self>) -> Div {
        let mut now = self.s.clone();
        let on = *get(&mut now);
        setting(title, about, switch(id, title, on, pick(cx, move |me, on: bool, cx| me.set(cx, move |s| *get(s) = on))))
    }

    /// Apps in a list, each with a button to take it out.
    fn app_list(&self, id: &'static str, apps: &BTreeSet<String>, what: PickFor, get: fn(&mut Settings) -> &mut BTreeSet<String>, cx: &mut Context<Self>) -> Div {
        div().col().pb(r(12.)).gap(r(10.)).items_start()
            .when(!apps.is_empty(), |d| d.child(div().flex().flex_row().flex_wrap().gap(r(6.)).children(apps.iter().map(|a| {
                let gone = a.clone();
                div().row().gap(r(2.)).h(r(28.)).pl(r(10.)).rounded(r(CONTROL)).bg(HOVER).child(names::plain(a)).child(icon_button(SharedString::from(format!("{id}-{a}")), "x", "Take out").on(act(cx, move |me, cx| { let a = gone.clone(); me.set(cx, move |s| { get(s).remove(&a); }) })))
            }))))
            .child(button(id, "Add app").icon("plus").on(act(cx, move |me, cx| me.pick_app(what, cx))))
    }

    pub fn settings(&mut self, cx: &mut Context<Self>) -> Div {
        let tabs = div().row().flex_wrap().gap(r(2.)).mb(r(22.)).ml(r(-10.)).children(TABS.iter().map(|(t, name)| {
            let t = *t;
            tab(*name, *name, None, t == self.tab, act(cx, move |me, cx| { me.tab = t; cx.notify(); }))
        }));
        let body = match self.tab {
            Tab::General => self.general(cx), Tab::Engine => self.engine_tab(cx), Tab::Playing => self.playing(cx), Tab::Overlay => self.overlay_tab(cx),
            Tab::Maintenance => self.maintenance(cx), Tab::Look => self.look_tab(cx), Tab::About => self.about(cx),
        };
        div().col().child(tabs).child(rise(SharedString::from(format!("tab-{}", self.tab as u8)), body, 200))
    }

    fn general(&mut self, cx: &mut Context<Self>) -> Div {
        let at = Page::ALL.iter().position(|p| p.1 == self.s.start_page).or(Some(0));
        div().col()
            .child(setting("Start with Windows", "The engine starts when you sign in, without opening a window.", match self.autostart { None => spinner(15.).text_color(SOFT).into_any_element(), Some(on) => switch("auto", "Start with Windows", on, pick(cx, |me, on, cx| me.set_autostart(on, cx))).into_any_element() }))
            .child(setting("Open on", "The page you see first.", select("start-page", Page::ALL.iter().map(|p| p.2.into()).collect(), at, pick(cx, |me, i: usize, cx| me.set(cx, move |s| s.start_page = Page::ALL[i].1.into())))))
            .child(self.toggle("notify", "Notifications", "A quiet message when maintenance has cleaned up. Never while you play.", |s| &mut s.notify, cx))
            .child(setting("Undo everything", "Puts every Windows setting back to how it was before Vector.", button("undo", "Undo").danger().disabled(self.running()).on(act(cx, |me, cx| { me.dialog = Some(Dialog::Undo); cx.notify(); }))))
    }

    fn engine_tab(&mut self, cx: &mut Context<Self>) -> Div {
        const WHEN: [Engine; 3] = [Engine::Off, Engine::Games, Engine::Always];
        const HOW: [(Strength, &str); 3] = [(Strength::Gentle, "Only steps in when an app is clearly in the way."), (Strength::Normal, "Keeps background apps calm whenever you're doing something."), (Strength::Strong, "Holds everything back except the app you're using.")];
        let at = WHEN.iter().position(|e| *e == self.s.engine).unwrap_or(2);
        let how = HOW.iter().position(|e| e.0 == self.s.strength).unwrap_or(1);
        let paused = self.engine.as_ref().map_or(0, |e| e.paused_until - now());
        let page = div().col().when(paused > 0, |d| d.child(div().row().gap(r(10.)).mb(r(16.)).child(note(WARN, "pause", format!("The engine is paused for another {} min.", (paused + 59) / 60)).flex_1())
            .child(button("resume", "Resume").on(act(cx, |me, cx| { host::resume(); if let Some(e) = &mut me.engine { e.paused_until = 0; } cx.notify(); })))));
        let page = page.child(setting("When it works", "The engine runs quietly in the background and uses almost nothing itself.", segmented("when", &["Off", "Gaming", "Always"], at, pick(cx, |me, i: usize, cx| me.set_engine(WHEN[i], cx)))));
        if self.s.engine == Engine::Off { return page; }
        let (never, ignored) = (self.s.never_touch.clone(), self.s.ignored_heavy.len());
        page.child(setting("Strength", HOW[how].1, segmented("how", &["Gentle", "Normal", "Strong"], how, pick(cx, |me, i: usize, cx| me.set(cx, move |s| s.strength = HOW[i].0)))))
            .child(self.toggle("fg", "Put the app you're using first", "It gets processor time before everything else.", |s| &mut s.boost_foreground, cx))
            .child(self.toggle("bg", "Keep background apps calm", "Busy apps you aren't looking at get less. Music, calls and downloads you can hear are left alone.", |s| &mut s.calm_background, cx))
            .child(self.toggle("trim", "Free memory when it runs low", "Takes back memory that apps in the background aren't using.", |s| &mut s.trim_memory, cx))
            .when(self.s.trim_memory, |d| d.child(setting("Runs low means", "Memory is freed when less than this is left.", slider("floor", "Free memory below", self.s.memory_floor, 5..=40, 5, "%", pick(cx, |me, v: u32, cx| me.set(cx, move |s| s.memory_floor = v))))))
            .child(self.toggle("batt", "Work on battery too", "Calm background apps also make the battery last longer.", |s| &mut s.on_battery, cx))
            .child(self.toggle("heavy", "Point out heavy apps", "Home shows apps that use a lot, so you can close them.", |s| &mut s.suggest_heavy, cx))
            .when(ignored > 0, |d| d.child(setting("Ignored apps", format!("{} no longer shown on Home.", count(ignored, "app is", "apps are")), button("unignore", "Show them again").on(act(cx, |me, cx| me.set(cx, |s| s.ignored_heavy.clear()))))))
            .child(setting("Never touch", "Vector leaves these apps completely alone.", div()).min_h(r(0.)))
            .child(self.app_list("never", &never, PickFor::NeverTouch, |s| &mut s.never_touch, cx))
    }

    fn playing(&mut self, cx: &mut Context<Self>) -> Div {
        let close = self.s.close_list.clone();
        div().col().child(div().text_color(SOFT).mb(r(18.)).child("Switched on when a game starts, and put back the moment it closes."))
            .child(self.toggle("speed", "Full speed", "Switches to the fastest power plan.", |s| &mut s.full_speed, cx))
            .child(self.toggle("tune", "Find the best frame rate", "Measures each game for a while and picks a rate it can hold without dips.", |s| &mut s.auto_tune, cx))
            .child(self.toggle("timer", "Precise timing", "Windows keeps time more exactly, so frames come out more even.", |s| &mut s.precise_timer, cx))
            .child(self.toggle("saver", "Hold back battery saver", "So it doesn't slow the game down halfway.", |s| &mut s.hold_battery_saver, cx))
            .child(self.toggle("dnd", "Do not disturb", "No notifications over your game.", |s| &mut s.dnd, cx))
            .child(self.toggle("upd", "Pause Windows updates", "No downloads or installs in the background.", |s| &mut s.pause_updates, cx))
            .child(self.toggle("guard", "Keep the connection for the game", "Windows' own background downloads wait until you're done.", |s| &mut s.bandwidth_guard, cx))
            .child(self.toggle("wifi", "Stop looking for Wi-Fi networks", "Looking for networks makes the ping jump every minute or so.", |s| &mut s.pause_wifi_scan, cx))
            .child(self.toggle("close", "Close apps while playing", "Closes the apps you pick. Apps with unsaved work stay open.", |s| &mut s.close_while_gaming, cx))
            .when(self.s.close_while_gaming, |d| d.child(self.app_list("close-list", &close, PickFor::CloseList, |s| &mut s.close_list, cx)).child(self.toggle("reopen", "Open them again after", "When you stop playing.", |s| &mut s.reopen_after, cx)))
    }

    fn overlay_tab(&mut self, cx: &mut Context<Self>) -> Div {
        const CORNERS: [(Corner, &str); 4] = [(Corner::TopLeft, "Top left"), (Corner::TopRight, "Top right"), (Corner::BottomLeft, "Bottom left"), (Corner::BottomRight, "Bottom right")];
        let o = self.s.overlay.clone();
        let page = div().col().child(self.toggle("ov-on", "Stats overlay", "A small pill over your game. It's Vector's own window, the game isn't touched.", |s| &mut s.overlay.on, cx));
        if !o.on { return page; }
        // The real text from the engine, with this PC's live numbers.
        let line = overlay::line(&o, Some(&Stats { fps: 144., low1: 121., low5: 130., frame_ms: 6.9, frames: 900 }), &self.sample);
        let k = o.scale as f32 / 100.;
        let pill = div().row().h(r(28. * k)).px(r(11. * k)).gap(r(4. * k)).rounded(r(8. * k)).bg(fade(BG, o.opacity as f32 / 100.)).border_1().border_color(LINE_STRONG).whitespace_nowrap().children(line.into_iter().map(|(t, tone)| match tone {
            Tone::Gap => div().w(r(4. * k)),
            Tone::Value => div().num().strong().text_size(r(13. * k)).child(t),
            Tone::Warn => div().num().medium().text_size(r(11.5 * k)).text_color(WARN).child(t),
            Tone::Label => div().num().medium().text_size(r(11.5 * k)).text_color(fade(TEXT, 0.62)).child(t),
        }));
        let m = r(o.margin as f32);
        let spot = div().absolute().child(pill);
        let spot = match o.corner { Corner::TopLeft => spot.top(m).left(m), Corner::TopRight => spot.top(m).right(m), Corner::BottomLeft => spot.bottom(m).left(m), Corner::BottomRight => spot.bottom(m).right(m) };
        let at = CORNERS.iter().position(|c| c.0 == o.corner);
        page.child(div().relative().h(r(190.)).mb(r(22.)).rounded(r(CARD)).overflow_hidden().border_1().border_color(LINE).bg(linear_gradient(155., linear_color_stop(rgb(0x3d4f6b), 0.), linear_color_stop(rgb(0x171c28), 1.))).child(spot))
            .child(setting("Corner", "", select("corner", CORNERS.iter().map(|c| c.1.into()).collect(), at, pick(cx, |me, i: usize, cx| me.set(cx, move |s| s.overlay.corner = CORNERS[i].0)))))
            .child(setting("Size", "", slider("scale", "Size", o.scale, 80..=160, 10, "%", pick(cx, |me, v: u32, cx| me.set(cx, move |s| s.overlay.scale = v)))))
            .child(setting("Background", "", slider("opacity", "Background", o.opacity, 0..=100, 5, "%", pick(cx, |me, v: u32, cx| me.set(cx, move |s| s.overlay.opacity = v)))))
            .child(setting("Distance from the edge", "", slider("margin", "Distance from the edge", o.margin, 0..=60, 2, " px", pick(cx, |me, v: u32, cx| me.set(cx, move |s| s.overlay.margin = v)))))
            .child(section("What it shows").mt(r(34.))
                .child(self.toggle("o-low", "Lowest frame rate", "How it feels in the worst moments (1% low).", |s| &mut s.overlay.low, cx))
                .child(self.toggle("o-ft", "Time per frame", "", |s| &mut s.overlay.frametime, cx))
                .child(self.toggle("o-gpu", "Graphics load", "", |s| &mut s.overlay.gpu, cx))
                .child(self.toggle("o-cpu", "Processor load", "", |s| &mut s.overlay.cpu, cx))
                .child(self.toggle("o-temp", "Temperatures", "Turns orange when it gets too warm.", |s| &mut s.overlay.temp, cx))
                .child(self.toggle("o-mem", "Memory", "", |s| &mut s.overlay.memory, cx))
                .child(self.toggle("o-clock", "Clock", "", |s| &mut s.overlay.clock, cx)))
            .child(section("Keyboard").child(self.toggle("o-key", "Show and hide with Alt+F", "Ctrl+Alt+F if another app already uses it. Only works while you play.", |s| &mut s.overlay_hotkey, cx)))
    }

    fn maintenance(&mut self, cx: &mut Context<Self>) -> Div {
        const EVERY: [Schedule; 4] = [Schedule::Off, Schedule::Daily, Schedule::Weekly, Schedule::Monthly];
        let at = EVERY.iter().position(|e| *e == self.s.schedule).unwrap_or(2);
        let busy = self.busy.contains("maintenance");
        let last = match self.s.last_maintenance { 0 => "Not run yet.".into(), t => match super::home::ago(vector_core::engine::now() - t).as_str() { "Now" => "Last run just now.".into(), "Yesterday" => "Last run yesterday.".into(), a => format!("Last run {a} ago.") } };
        let mut page = div().col()
            .child(self.toggle("keep", "Keep improvements on", "Windows updates sometimes change settings back. Vector puts them right again.", |s| &mut s.keep_tweaks, cx))
            .child(setting("Clean up by itself", "Only when you aren't playing, and never in the middle of something fullscreen.", segmented("every", &["Off", "Daily", "Weekly", "Monthly"], at, pick(cx, |me, i: usize, cx| me.set(cx, move |s| s.schedule = EVERY[i])))));
        if self.s.schedule != Schedule::Off {
            page = page.child(setting("Not before", "If the PC is off then, it happens the next time you use it.", select("hour", (0..24).map(|h| format!("{h:02}:00").into()).collect(), Some(self.s.schedule_hour as usize), pick(cx, |me, i: usize, cx| me.set(cx, move |s| s.schedule_hour = i as u32)))));
        }
        page = page.child(setting("Do it now", last, button("now", "Run now").busy(busy).on(act(cx, |me, cx| {
            me.busy.insert("maintenance".into());
            cx.notify();
            let s = me.s.clone();
            me.load(cx, move || (maintenance::run(&s), Settings::load()), |me, (o, s), cx| {
                me.busy.remove("maintenance");
                me.s.last_maintenance = s.last_maintenance;
                me.toast(if o.freed > 0 { format!("Cleaned up {}", bytes(o.freed)) } else { "Everything was already clean".into() }, cx);
                me.refresh(cx);
            });
        })))).mb(r(30.));
        page.child(section("What gets cleaned").mt(r(34.)).children(cleaner::categories().iter().map(|c| {
            let id = c.id;
            setting(c.name, c.desc, switch(id, c.name, self.s.clean_ids.contains(id), pick(cx, move |me, on: bool, cx| me.set(cx, move |s| { if on { s.clean_ids.insert(id.into()); } else { s.clean_ids.remove(id); } }))))
        }))).child(section_with("History", button("clear", "Clear").ghost().on(act(cx, |me, cx| { activity::clear(); me.activity.clear(); cx.notify(); }))).child(div().pt(r(12.)).border_t_1().border_color(LINE).text_color(SOFT).child("The activity list on Home. It stays on this PC.")))
    }

    fn look_tab(&mut self, cx: &mut Context<Self>) -> Div {
        const ROOM: [Density; 3] = [Density::Compact, Density::Normal, Density::Roomy];
        let size = SIZES.iter().position(|s| *s == self.s.text_size).unwrap_or(1);
        let room = ROOM.iter().position(|d| *d == self.s.density).unwrap_or(1);
        let me = cx.entity();
        let relook = move |change: Box<dyn Fn(&mut Settings) + Send>, w: &mut Window, cx: &mut App| me.update(cx, |me, cx| { me.set(cx, move |s| change(s)); me.look(w, cx); });
        let (r1, r2) = (relook.clone(), relook);
        const KEYS: [(&str, &[&str]); 6] = [("Open a page, in the order of the list on the left", &["Ctrl", "1 to 9"]), ("Go back, also with the mouse's back button", &["Alt", "←"]), ("Settings", &["Ctrl", ","]),
            ("Check everything on the page again", &["F5"]), ("Move through buttons and switches", &["Tab"]), ("Close a question or a game's page", &["Esc"])];
        div().col()
            .child(setting("Size", "Makes everything in the window bigger or smaller.", segmented("size", &["Small", "Normal", "Large", "Larger"], size, move |i, w, cx| r1(Box::new(move |s| s.text_size = SIZES[i]), w, cx))))
            .child(setting("Spacing", "How close things sit.", segmented("room", &["Compact", "Normal", "Roomy"], room, pick(cx, |me, i: usize, cx| me.set(cx, move |s| s.density = ROOM[i])))))
            .child(setting("Animations", "Turn off if you'd rather have everything happen right away.", switch("anim", "Animations", self.s.animations, move |on, w, cx| r2(Box::new(move |s| s.animations = on), w, cx))).mb(r(30.)))
            .child(section("Keyboard").child(rows_box().children(KEYS.iter().enumerate().map(|(i, (what, keys))| item(("key", i), 42.).child(div().flex_1().min_w_0().child(*what)).child(div().row().gap(r(4.)).children(keys.iter().map(|k| key(k))))))))
    }

    /// What helps to find a problem. Shown to nobody until you paste it somewhere.
    fn details(&self) -> String {
        let i = self.info.clone().unwrap_or_default();
        let crash = std::fs::read_to_string(settings::data_dir().join("crash.txt")).map(|c| c.lines().take(4).collect::<Vec<_>>().join("\r\n")).unwrap_or_else(|_| "none".into());
        format!("Vector {}\r\n{}\r\n{}\r\n{}, {}, {} GB memory\r\nEngine: {:?}, running: {}\r\nLast crash: {crash}", vector_core::VERSION, i.windows, i.model, i.cpu, i.gpus.join(", "), i.memory_gb, self.s.engine, self.engine.is_some())
    }

    fn about(&mut self, cx: &mut Context<Self>) -> Div {
        let (text, control): (String, AnyElement) = match &self.updating {
            Updating::No => ("Vector can look for a new version.".into(), button("upd", "Check now").on(act(cx, |me, cx| me.check_update(true, cx))).into_any_element()),
            Updating::Checking => ("Looking for a new version.".into(), button("upd", "Check now").busy(true).into_any_element()),
            Updating::Latest => ("You have the newest version.".into(), button("upd", "Check again").on(act(cx, |me, cx| me.check_update(true, cx))).into_any_element()),
            Updating::Found(rel) => (format!("Version {} is ready.", rel.version), button("upd", "See what's new").primary().on(act(cx, |me, cx| { me.dialog = Some(Dialog::Update); cx.notify(); })).into_any_element()),
            Updating::Downloading(rel, p) => (format!("Getting version {}. Vector starts again by itself.", rel.version), div().w(r(160.)).child(bar("dl", *p, ACCENT_SOFT)).into_any_element()),
            Updating::Failed(e) => (format!("That didn't work: {e}"), button("upd", "Try again").on(act(cx, |me, cx| me.check_update(true, cx))).into_any_element()),
        };
        let link = |id: &'static str, label: &'static str, url: String| button(id, label).icon("external-link").on(move |_, cx| cx.open_url(&url));
        let repo = format!("https://github.com/{}", vector_core::REPO);
        div().col()
            .child(div().row().gap(r(16.)).pb(r(26.)).child(logo(56.)).child(div().col().child(div().display(20.).child("Vector")).child(div().text_color(SOFT).child(format!("Version {}", vector_core::VERSION)))))
            .child(setting("Updates", text, control))
            .child(self.toggle("auto-upd", "Look for updates by itself", "Asks GitHub once when you open Vector. Nothing about you or your PC is sent.", |s| &mut s.check_updates, cx))
            .child(setting("Source code", "Vector is open. Anyone can read what it does.", link("src", "GitHub", repo.clone())))
            .child(setting("Report a problem", "Copy the details first and paste them in. They say which version, Windows and PC this is, and nothing is sent by itself.", div().row().gap(r(8.))
                .child(button("details", "Copy details").icon("copy").on(act(cx, |me, cx| { cx.write_to_clipboard(ClipboardItem::new_string(me.details())); me.toast("Copied. Paste it in your report.", cx); }))).child(link("bug", "Open an issue", format!("{repo}/issues/new")))))
            .child(setting("Vector's files", "Your settings and everything needed to undo.", button("data", "Open folder").icon("folder-open").on(|_, cx| cx.reveal_path(&settings::data_dir().join("config.json")))))
            .child(div().mt(r(22.)).small().text_color(FAINT).child("Made with Rust and GPUI. Icons by Lucide, typeface Inter by Rasmus Andersson."))
    }
}
