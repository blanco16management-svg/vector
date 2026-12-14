//! Startup apps, clean up, and removing apps that came with Windows.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use vector_core::engine::activity;
use vector_core::{plain_error, system::{apps, cleaner, startup}};

impl Vector {
    fn mark_startup(&mut self, id: &str, on: bool) { if let Some(a) = self.startup.get_mut().and_then(|l| l.iter_mut().find(|a| a.id == id)) { a.enabled = on; } }

    pub fn startup_page(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(all) = self.startup.get() else { return loading("Looking at what starts with Windows") };
        if all.is_empty() { return empty("power", "Nothing starts with Windows", "Apps that start by themselves show up here."); }
        let on = all.iter().filter(|a| a.enabled).count();
        let rows: Vec<_> = all.iter().enumerate().map(|(i, a)| {
            let id = a.id.clone();
            let who = a.publisher.clone().unwrap_or_else(|| a.exe.as_ref().map_or_else(|| a.command.clone(), |e| e.display().to_string()));
            item(("app", i), 54.).child(div().col().flex_1().min_w_0().child(div().medium().truncate().child(a.name.clone())).child(div().small().text_color(FAINT).truncate().child(who)))
                .child(switch(("sw", i), a.name.clone(), a.enabled, pick(cx, move |me, on: bool, cx| {
                    me.mark_startup(&id, on);
                    me.flip();
                    cx.notify();
                    let (i1, i2) = (id.clone(), id.clone());
                    me.load(cx, move || startup::set_enabled(&i1, on).map_err(|e| plain_error(&e)), move |me, r, cx| if let Err(e) = r { me.mark_startup(&i2, !on); me.fail(format!("That didn't work: {e}"), cx) });
                })))
        }).collect();
        div().col().child(div().mb(r(24.)).text_color(SOFT).max_w(r(520.)).child("Fewer apps here means a faster start and more free memory. Turning one off doesn't remove it, and you can still open it yourself."))
            .child(section(format!("{on} of {} start with Windows", all.len())).child(rows_box().children(rows)))
    }

    fn clean(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<&'static str> = cleaner::categories().iter().map(|c| c.id).filter(|id| self.picked.contains(id)).collect();
        (self.cleaning, self.cleaned) = (ids.first().copied(), None);
        cx.notify();
        self.clean_next(ids, 0, None, cx);
    }
    /// One kind after another, so you can see where it is.
    fn clean_next(&mut self, mut left: Vec<&'static str>, freed: u64, error: Option<String>, cx: &mut Context<Self>) {
        if left.is_empty() {
            (self.cleaning, self.cleaned) = (None, Some(freed));
            if freed > 0 { activity::log(activity::Kind::Clean, format!("Cleaned up {}", bytes(freed)), ""); }
            if let Some(e) = error { self.fail(format!("Not everything could be cleaned: {e}"), cx); }
            return self.load(cx, vector_core::engine::info::read, |me, i, _| me.info = Some(i)); // there's more free space now
        }
        let id = left.remove(0);
        self.cleaning = Some(id);
        self.load(cx, move || (cleaner::clean(id).map_err(|e| plain_error(&e)), cleaner::size(id)), move |me, (r, size), cx| {
            me.sizes.insert(id, size);
            let (n, e) = match r { Ok(n) => (n, None), Err(e) => (0, Some(e)) };
            me.clean_next(left, freed + n, error.or(e), cx);
        });
    }
    pub fn empty_bin_and_clean(&mut self, cx: &mut Context<Self>) { self.dialog = None; self.clean(cx); }

    pub fn cleaner_page(&mut self, cx: &mut Context<Self>) -> Div {
        let cats = cleaner::categories();
        let picked: u64 = cats.iter().filter(|c| self.picked.contains(c.id)).filter_map(|c| self.sizes.get(c.id)).sum();
        let measuring = self.sizes.len() < cats.len();
        let going = self.cleaning.and_then(|id| cats.iter().find(|c| c.id == id));
        let bin = self.picked.contains("recycle-bin") && self.sizes.get("recycle-bin").is_some_and(|n| *n > 0);
        let rows: Vec<_> = cats.iter().map(|c| {
            let id = c.id;
            div().row().gap(r(20.)).min_h(r(58.)).py(r(11.)).border_t_1().border_color(LINE)
                .child(div().col().flex_1().min_w_0().child(div().medium().child(c.name)).child(div().text_color(SOFT).child(c.desc)))
                .child(div().num().text_color(SOFT).flex_none().child(match self.sizes.get(id) { None => "…".into(), Some(0) => "Empty".into(), Some(n) => bytes(*n) }))
                .child(switch(id, c.name, self.picked.contains(id), pick(cx, move |me, on: bool, cx| { if on { me.picked.insert(id); } else { me.picked.remove(id); } me.cleaned = None; cx.notify(); })))
        }).collect();
        // Right after cleaning the big number is what came free, and not the little that couldn't go.
        let (big, small) = match (self.cleaned, going) {
            (_, Some(c)) => (bytes(picked), format!("Cleaning {}", in_sentence(c.name))),
            (Some(0), _) => ("All clean".into(), "There was nothing left to clean up.".into()),
            (Some(n), _) => (bytes(n), match &self.info { Some(i) => format!("cleaned up. {} free on your drive now.", bytes(i.disk_free)), None => "cleaned up".into() }),
            _ if measuring && picked == 0 => ("…".into(), "Measuring".into()),
            _ if picked == 0 => ("All clean".into(), "Pick more below if you want to free more space.".into()),
            _ => (bytes(picked), "can be cleaned up".into()),
        };
        div().col()
            .child(div().col().items_center().text_center().pt(r(14.)).pb(r(34.))
                .child(div().num().display(56.).child(big)).child(div().text_color(SOFT).child(small))
                .child(div().row().gap(r(8.)).mt(r(20.)).child(if self.cleaned.is_some() { button("clean", "Done").big().on(act(cx, |me, cx| { me.cleaned = None; cx.notify(); })) } else {
                    button("clean", "Clean up").primary().big().busy(going.is_some()).disabled(picked == 0).on(act(cx, move |me, cx| if bin { me.dialog = Some(Dialog::EmptyBin); cx.notify(); } else { me.clean(cx) }))
                })))
            .child(section("What to clean").children(rows))
            .child(div().row().gap(r(16.)).justify_between().child(div().flex_1().min_w_0().text_color(FAINT).small().child("Your documents, downloads, passwords and browser data are never touched."))
                .child(button("auto-clean", "Let Vector do this by itself").ghost().on(act(cx, |me, cx| me.open_settings(Tab::Maintenance, cx)))))
    }

    pub fn apps_page(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(all) = self.store.get() else { return loading("Looking at your apps") };
        let row = |a: &apps::StoreApp| {
            let (id, on, busy) = (a.id.clone(), self.store_picked.contains(&a.id), self.busy.contains(&a.id));
            let name = SharedString::from(format!("app-{}", a.id));
            choice(name, Role::CheckBox, a.name.clone().into(), 45., |d| d.aria_toggled(if on { Toggled::True } else { Toggled::False })
                .when(!busy, |d| d.on_click(cx.listener(move |me, _, _, cx| { if !me.store_picked.remove(&id) { me.store_picked.insert(id.clone()); } cx.notify(); })))
                .child(if busy { div().size(r(16.)).flex_none().child(spinner(16.).text_color(SOFT)) } else { tick(on) })
                .child(div().flex_1().min_w_0().truncate().medium().when(busy, |d| d.text_color(FAINT)).child(a.name.clone())).when(busy, |d| d.child(div().small().text_color(FAINT).child("Removing"))))
        };
        let junk: Vec<_> = all.iter().filter(|a| a.junk).collect();
        let every = junk.iter().all(|a| self.store_picked.contains(&a.id));
        let ids: Vec<String> = junk.iter().map(|a| a.id.clone()).collect();
        let pick_all = button("all-junk", if every { "Select none" } else { "Select all" }).ghost().on(act(cx, move |me, cx| { for id in &ids { if every { me.store_picked.remove(id); } else { me.store_picked.insert(id.clone()); } } cx.notify(); }));
        let rest: Vec<_> = all.iter().filter(|a| !a.junk).map(row).collect();
        let first = if junk.is_empty() { section("Most people don't need these").child(div().pt(r(12.)).border_t_1().border_color(LINE).text_color(FAINT).child("None left. Nice and clean.")) } else {
            section_with("Most people don't need these", pick_all).child(rows_box().children(junk.into_iter().map(row)))
        };
        div().col().child(div().mb(r(24.)).text_color(SOFT).max_w(r(560.)).child("Select what you don't use, then remove it all at once. You can get any of these back from the Microsoft Store.")).child(first)
            .when(!rest.is_empty(), |d| d.child(section("Everything else").child(rows_box().children(rest))))
    }

    pub fn ask_remove(&mut self, cx: &mut Context<Self>) {
        let list: Vec<_> = self.store.get().into_iter().flatten().filter(|a| self.store_picked.contains(&a.id)).cloned().collect();
        if !list.is_empty() { self.dialog = Some(Dialog::Remove(list)); cx.notify(); }
    }

    /// One after another, because Windows only removes one app at a time anyway.
    pub fn remove_apps(&mut self, list: Vec<apps::StoreApp>, cx: &mut Context<Self>) {
        for a in &list { self.busy.insert(a.id.clone()); self.store_picked.remove(&a.id); }
        cx.notify();
        self.remove_next(list, vec![], vec![], cx);
    }
    fn remove_next(&mut self, mut left: Vec<apps::StoreApp>, mut gone: Vec<String>, mut failed: Vec<String>, cx: &mut Context<Self>) {
        if left.is_empty() {
            if !gone.is_empty() {
                let text = if gone.len() == 1 { format!("{} is gone", gone[0]) } else { format!("{} apps are gone", gone.len()) };
                activity::log(activity::Kind::Clean, format!("Removed {}", count(gone.len(), "app", "apps")), gone.join(", "));
                self.toast(text, cx);
            }
            if !failed.is_empty() { self.fail(format!("Couldn't be removed: {}", failed.join(", ")), cx); }
            return;
        }
        let a = left.remove(0);
        let id = a.id.clone();
        self.load(cx, move || apps::remove(&id).map_err(|e| plain_error(&e)), move |me, r, cx| {
            me.busy.remove(&a.id);
            match r {
                Ok(()) => { if let Some(l) = me.store.get_mut() { l.retain(|x| x.id != a.id); } gone.push(a.name); }
                Err(e) => failed.push(format!("{} ({e})", a.name)),
            }
            me.remove_next(left, gone, failed, cx);
        });
    }
}
