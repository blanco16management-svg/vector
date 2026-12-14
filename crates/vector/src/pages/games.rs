//! The library, and what Vector does for each game.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use vector_core::settings::{GameProfile, exe_key};
use vector_core::system::{cores, display, gamekits, games::{self, Game}, nvidia};

/// What this PC and this game can do. Read once when the game is opened, because some of it means asking the driver or reading files.
pub struct Tuning { nvidia: bool, hz: u32, modes: Vec<String>, fast_cores: bool, preset: Option<(&'static str, &'static str, bool, bool)>, gpu: bool, cpu: bool, net: bool }
impl Tuning {
    fn read(g: &Game) -> Self {
        let key = g.exe.as_deref().map(exe_key).unwrap_or_default();
        Self {
            nvidia: nvidia::present(), hz: display::refresh_rate(None), modes: display::stretch_modes().iter().map(|m| format!("{}x{}", m.width, m.height)).collect(), fast_cores: cores::useful(),
            preset: gamekits::preset_for(g).map(|k| (k.title, k.desc, k.ready(), k.is_on())),
            gpu: g.exe.as_deref().is_some_and(games::gpu_high), cpu: games::cpu_high(&key), net: games::net_priority(&key),
        }
    }
    fn switch(&mut self, id: &str) -> &mut bool { match id { "gpu" => &mut self.gpu, "cpu" => &mut self.cpu, _ => &mut self.net } }
}

fn played(g: &Game) -> String {
    let now = vector_core::engine::now();
    match (g.minutes.filter(|m| *m > 0), g.last_played) {
        (Some(m), _) if m >= 120 => format!("{} hours played", m / 60),
        (Some(m), _) => format!("{m} minutes played"),
        (_, Some(t)) if t > 0 => match super::home::ago(now - t).as_str() { "Now" => "Played just now".into(), "Yesterday" => "Played yesterday".into(), a => format!("Played {a} ago") },
        _ => g.launcher.into(),
    }
}

fn poster(g: &Game, icon_size: f32) -> AnyElement {
    match g.poster.clone() {
        Some(p) => img(p).size_full().rounded(r(CARD - 1.)).object_fit(ObjectFit::Cover).into_any_element(),
        None => div().size_full().row().justify_center().child(icon("gamepad-2", icon_size).text_color(FAINT)).into_any_element(),
    }
}

impl Vector {
    pub fn add_game(&mut self, cx: &mut Context<Self>) {
        let ask = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose the game's .exe file".into()) });
        cx.spawn(async move |me, cx| if let Ok(Ok(Some(p))) = ask.await {
            let _ = me.update(cx, |me, cx| {
                let Some(p) = p.into_iter().next() else { return };
                if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) { return me.fail("Pick the game's .exe file.", cx); }
                me.set(cx, move |s| if !s.custom_games.contains(&p) { s.custom_games.push(p.clone()) });
                me.load_games(false, cx);
            });
        }).detach();
    }

    pub fn open_game(&mut self, g: &Game, cx: &mut Context<Self>) {
        self.game = Some(g.id.clone());
        self.scroll.remove("one-game"); // a game always opens at the top
        self.tuning = None;
        cx.notify();
        let g = g.clone();
        self.load(cx, move || Tuning::read(&g), |me, t, _| me.tuning = Some(t));
    }

    fn play(&mut self, g: Game, cx: &mut Context<Self>) {
        self.toast(format!("Starting {}", g.name), cx);
        self.load(cx, move || games::launch(&g).map_err(|e| vector_core::plain_error(&e)), |me, r, cx| if let Err(e) = r { me.fail(format!("The game didn't start: {e}"), cx) });
    }

    pub fn games_page(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(all) = self.games.get() else { return loading("Looking for your games") };
        if let Some(g) = self.game.as_ref().and_then(|id| all.iter().find(|g| &g.id == id)) { let g = g.clone(); return self.game_detail(g, cx); }
        if all.is_empty() {
            return empty("gamepad-2", "No games found", "Vector looks in Steam, Epic, Xbox, GOG, Battle.net, EA, Ubisoft, Riot and Roblox. You can also add any game yourself.")
                .child(div().mt(r(10.)).child(button("add", "Add game").primary().on(act(cx, |me, cx| me.add_game(cx)))));
        }
        let playing = self.engine.as_ref().and_then(|e| e.playing.as_ref()).map(|p| p.exe.to_lowercase());
        let mut list: Vec<Game> = all.clone();
        list.sort_by_key(|g| (!self.s.favorites.contains(&g.id), std::cmp::Reverse(g.last_played.unwrap_or(0)), g.name.to_lowercase()));
        // As many as fit at a good size: three in a small window, six in a large one.
        let cols = (((self.room - 212. - 56.).min(1024.) + 16.) / 176.).clamp(3., 6.) as u16;
        div().grid().grid_cols(cols).gap(r(16.)).children(list.into_iter().map(|g| {
            let fav = self.s.favorites.contains(&g.id);
            let live = playing.is_some() && g.exe.as_deref().map(exe_key) == playing;
            let group = SharedString::from(format!("g-{}", g.id));
            let (g1, g2, id) = (g.clone(), g.clone(), g.id.clone());
            stop(group.clone(), div().id(group.clone()).group(group.clone()).role(Role::Button).aria_label(g.name.clone()).col().min_w_0().p(r(3.)).m(r(-4.)).border_1().border_color(fade(LINE, 0.)).rounded(r(CARD + 4.)).focus_visible(|s| s.border_color(FOCUS)).on_click(cx.listener(move |me, _, _, cx| me.open_game(&g1, cx)))
                .child(div().relative().w_full().aspect_ratio(2. / 3.).rounded(r(CARD)).bg(RAISED).border_1().border_color(LINE).group_hover(group.clone(), |s| s.border_color(fade(TEXT, 0.3)))
                    .child(poster(&g, 26.))
                    .child(div().absolute().top(r(6.)).right(r(6.)).rounded(r(CONTROL)).bg(rgba(0x0e0f11cc)).when(!fav, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                        .child(icon_button(SharedString::from(format!("fav-{id}")), "star", if fav { "Remove from favourites" } else { "Add to favourites" }).on(act(cx, move |me, cx| { let id = id.clone(); me.set(cx, move |s| if !s.favorites.remove(&id) { s.favorites.insert(id.clone()); }) }))))
                    .child(div().absolute().bottom(r(8.)).left(r(8.)).invisible().group_hover(group.clone(), |s| s.visible()).child(button(SharedString::from(format!("play-{}", g.id)), "Play").primary().icon("play").on(act(cx, move |me, cx| me.play(g2.clone(), cx))))))
                .child(div().mt(r(8.)).medium().truncate().child(g.name.clone()))
                .child(div().small().truncate().text_color(if live { LIVE } else { FAINT }).child(if live { "Playing now".into() } else { played(&g) })))
        }))
    }

    fn change_profile(&mut self, key: String, cx: &mut Context<Self>, f: impl Fn(&mut GameProfile) + Send + 'static) { self.set(cx, move |s| f(s.profiles.entry(key.clone()).or_default())); }

    /// A Windows switch for this game, changed in the background.
    fn game_switch(&self, id: &'static str, title: &'static str, about: &'static str, on: bool, exe: &std::path::Path, cx: &mut Context<Self>) -> Div {
        let exe = exe.to_path_buf();
        setting(title, about, switch(id, title, on, pick(cx, move |me, on: bool, cx| {
            let put = |me: &mut Self, v: bool| if let Some(t) = &mut me.tuning { *t.switch(id) = v };
            put(me, on);
            cx.notify();
            let (exe, key) = (exe.clone(), exe_key(&exe));
            me.load(cx, move || match id { "gpu" => games::set_gpu_high(&exe, on), "cpu" => games::set_cpu_high(&key, on), _ => games::set_net_priority(&key, on) }.map_err(|e| vector_core::plain_error(&e)),
                move |me, r, cx| if let Err(e) = r { put(me, !on); me.fail(format!("That didn't work: {e}"), cx) });
        })))
    }

    fn game_detail(&mut self, g: Game, cx: &mut Context<Self>) -> Div {
        let (g1, dir, exe) = (g.clone(), g.dir.clone(), g.exe.clone());
        let custom = self.s.custom_games.iter().any(|c| Some(c) == g.exe.as_ref());
        let about = played(&g);
        let head = div().flex().flex_row().gap(r(22.)).mb(r(32.))
            .child(div().w(r(132.)).h(r(198.)).flex_none().rounded(r(CARD)).bg(RAISED).border_1().border_color(LINE).child(poster(&g, 30.)))
            .child(div().col().flex_1().min_w_0().justify_end().pb(r(2.))
                .child(div().display(26.).child(g.name.clone())).child(div().text_color(SOFT).mt(r(4.)).child(if about == g.launcher { about } else { format!("{}, {}", g.launcher, about.to_lowercase()) }))
                .child(div().row().gap(r(8.)).mt(r(18.)).child(button("play", "Play").primary().big().icon("play").on(act(cx, move |me, cx| me.play(g1.clone(), cx))))
                    .child(button("folder", "Open folder").big().icon("folder-open").on(act(cx, move |_, cx| cx.reveal_path(&dir))))
                    .when(custom, |d| d.child(button("remove", "Remove from list").big().ghost().on(act(cx, move |me, cx| {
                        let Some(exe) = exe.clone() else { return };
                        let back = exe.clone();
                        me.set(cx, move |s| s.custom_games.retain(|c| *c != exe));
                        me.game = None;
                        me.load_games(false, cx);
                        me.offer("Taken off the list. The game itself is still there.", "Undo", move |me, cx| { let e = back.clone(); me.set(cx, move |s| if !s.custom_games.contains(&e) { s.custom_games.push(e.clone()) }); me.load_games(false, cx); }, cx);
                    }))))));
        let Some(exe) = &g.exe else { return div().col().child(head).child(note(SOFT, "info", "Start the game once, then Vector knows which file to tune.")) };
        let Some(t) = &self.tuning else { return div().col().child(head).child(loading("Reading this game's settings")) };
        let (key, p, hz) = (exe_key(exe), self.s.profile(exe), t.hz);
        let mut page = div().col().child(head);

        if let Some((title, desc, ready, on)) = t.preset {
            let g = g.clone();
            page = page.child(section("Best settings").child(setting(title, if ready { desc.to_string() } else { "Start the game once so its settings file exists.".into() }, switch("preset", title, on, pick(cx, move |me, on: bool, cx| {
                let g = g.clone();
                if let Some(Tuning { preset: Some(k), .. }) = &mut me.tuning { k.3 = on; }
                cx.notify();
                me.load(cx, move || gamekits::preset_for(&g).map(|k| if on { k.apply() } else { k.revert() }).transpose().map_err(|e| vector_core::plain_error(&e)),
                    move |me, r, cx| match r { Err(e) => { if let Some(Tuning { preset: Some(k), .. }) = &mut me.tuning { k.3 = !on; } me.fail(format!("That didn't work: {e}"), cx) } Ok(_) => me.toast(if on { "Best settings are on. Restart the game to see them." } else { "Your old settings are back." }, cx) });
            })))));
        }

        let mut smooth = section("Even frames");
        if t.nvidia {
            let caps = [0u32, 30, 60, 90, 120, 144, 165, 240, 360];
            let names = caps.iter().map(|c| if *c == 0 { match p.tuned_fps { Some(t) if self.s.auto_tune => format!("Automatic ({t})").into(), _ => "Automatic".into() } } else { format!("{c} fps").into() }).collect();
            let (k1, k2) = (key.clone(), key.clone());
            smooth = smooth.child(setting("Cap the frame rate", format!("A steady rate feels smoother than a high one that jumps. Automatic fits your {hz} Hz screen and what this PC can hold."), switch("cap", "Cap the frame rate", p.cap, pick(cx, move |me, on, cx| me.change_profile(k1.clone(), cx, move |p| p.cap = on)))))
                .when(p.cap, |d| d.child(setting("Frame rate", "", select("cap-fps", names, caps.iter().position(|c| *c == p.cap_fps), pick(cx, move |me, i: usize, cx| me.change_profile(k2.clone(), cx, move |p| p.cap_fps = caps[i]))))));
        } else {
            smooth = smooth.child(setting("Cap the frame rate", "Vector can do this with NVIDIA graphics. On this PC, use the frame limit in the game's own settings.", div()));
        }
        if !t.modes.is_empty() {
            let keys: Vec<String> = std::iter::once(String::new()).chain(t.modes.iter().cloned()).collect();
            let names = keys.iter().map(|k| if k.is_empty() { "Off".into() } else { k.replace('x', " × ").into() }).collect();
            let at = keys.iter().position(|k| *k == p.stretch).or(Some(0));
            let k3 = key.clone();
            smooth = smooth.child(setting("Lower screen resolution while playing", "Gives a lot more frames. Your screen goes back when the game closes.", select("stretch", names, at, pick(cx, move |me, i: usize, cx| { let v = keys[i].clone(); me.change_profile(k3.clone(), cx, move |p| p.stretch = v.clone()) }))));
        }
        page = page.child(smooth);

        let k4 = key.clone();
        page = page.child(section("Priority")
            .child(self.game_switch("gpu", "Use the fast graphics card", "For PCs with two. Windows sometimes picks the slow one.", t.gpu, exe, cx))
            .child(self.game_switch("cpu", "More processor time", "The game goes first when other apps want the processor too.", t.cpu, exe, cx))
            .child(self.game_switch("net", "Network priority", "Marks the game's traffic so your router can send it first.", t.net, exe, cx))
            .when(t.fast_cores, |d| d.child(setting("Keep the fast cores free", "Your processor has fast and slow cores. Background apps get the slow ones while you play.", switch("fast", "Keep the fast cores free", p.fast_cores, pick(cx, move |me, on, cx| me.change_profile(k4.clone(), cx, move |p| p.fast_cores = on)))))));

        let at = match p.overlay { None => 0, Some(true) => 1, Some(false) => 2 };
        page.child(section("Stats overlay").child(setting("Show in this game", match g.anti_cheat {
            Some(a) => format!("This game uses {a}. Vector only draws its own window on top and never touches the game, but it stays hidden here unless you turn it on."),
            None => "Frame rate and temperatures in a corner. Vector never touches the game itself.".into(),
        }, segmented("ov", &["Auto", "Show", "Hide"], at, pick(cx, move |me, i: usize, cx| me.change_profile(key.clone(), cx, move |p| p.overlay = [None, Some(true), Some(false)][i]))))))
    }
}
