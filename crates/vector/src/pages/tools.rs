//! Startup apps, clean up, and removing apps that came with Windows.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};
use vector_core::engine::activity;
use vector_core::system::{apps, cleaner, startup};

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
                    cx.notify();
                    let (i1, i2) = (id.clone(), id.clone());
                    me.load(cx, move || startup::set_enabled(&i1, on).map_err(|e| format!("{e:#}")), move |me, r, cx| if let Err(e) = r { me.mark_startup(&i2, !on); me.fail(format!("That didn't work: {e}"), cx) });
                })))
        }).collect();
        div().col().child(div().mb(r(24.)).text_color(SOFT).max_w(r(520.)).child("Fewer apps here means a faster start and more free memory. Turning one off doesn't remove it, you can still open it yourself."))
            .child(section(format!("{on} of {} start with Windows", all.len())).child(rows_box().children(rows)))
    }

    fn clean(&mut self, cx: &mut Context<Self>) {
        self.cleaning = true;
        self.cleaned = None;
        cx.notify();
        let ids: Vec<&'static str> = self.picked.iter().copied().collect();
        self.load(cx, move || ids.into_iter().map(|id| cleaner::clean(id).map_err(|e| format!("{e:#}"))).collect::<Vec<_>>(), |me, r, cx| {
            me.cleaning = false;
            let freed: u64 = r.iter().flatten().sum();
            me.cleaned = Some(freed);
            if freed > 0 { activity::log(activity::Kind::Clean, format!("Cleaned up {}", bytes(freed)), ""); }
            if let Some(Err(e)) = r.into_iter().find(|x| x.is_err()) { me.fail(format!("Something couldn't be cleaned: {e}"), cx); }
            me.measure(cx);
        });
    }

    pub fn cleaner_page(&mut self, cx: &mut Context<Self>) -> Div {
        let cats = cleaner::categories();
        let picked: u64 = cats.iter().filter(|c| self.picked.contains(c.id)).filter_map(|c| self.sizes.get(c.id)).sum();
        let measuring = self.sizes.len() < cats.len();
        let rows: Vec<_> = cats.iter().map(|c| {
            let id = c.id;
            div().row().gap(r(20.)).min_h(r(58.)).py(r(11.)).border_t_1().border_color(LINE)
                .child(div().col().flex_1().min_w_0().child(div().medium().child(c.name)).child(div().text_color(SOFT).child(c.desc)))
                .child(div().num().text_color(SOFT).flex_none().child(match self.sizes.get(id) { None => "…".into(), Some(0) => "Empty".into(), Some(n) => bytes(*n) }))
                .child(switch(id, c.name, self.picked.contains(id), pick(cx, move |me, on: bool, cx| { if on { me.picked.insert(id); } else { me.picked.remove(id); } cx.notify(); })))
        }).collect();
        div().col()
            .child(div().col().items_center().text_center().pt(r(14.)).pb(r(34.))
                .child(div().num().display(56.).child(if measuring && picked == 0 { "…".to_string() } else { bytes(picked) }))
                .child(div().text_color(SOFT).child(match self.cleaned { Some(n) => format!("{} cleaned up", bytes(n)), None => "can be cleaned up".into() }))
                .child(div().mt(r(20.)).child(button("clean", "Clean up").primary().big().busy(self.cleaning).disabled(picked == 0).on(act(cx, |me, cx| me.clean(cx))))))
            .child(section("What to clean").children(rows))
            .child(div().text_color(FAINT).small().child("Your documents, downloads, passwords and browser data are never touched. Vector can also do this by itself, see Settings, Maintenance."))
    }

    pub fn apps_page(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(all) = self.store.get() else { return loading("Looking at your apps") };
        let row = |i: usize, a: &apps::StoreApp| {
            let (a1, busy) = (a.clone(), self.busy.contains(&a.id));
            item(("store", i), 46.).child(div().flex_1().min_w_0().truncate().medium().child(a.name.clone())).child(button(("rm", i), "Remove").busy(busy).on(act(cx, move |me, cx| { me.dialog = Some(Dialog::Remove(a1.clone())); cx.notify(); })))
        };
        let junk: Vec<_> = all.iter().enumerate().filter(|a| a.1.junk).map(|(i, a)| row(i, a)).collect();
        let rest: Vec<_> = all.iter().enumerate().filter(|a| !a.1.junk).map(|(i, a)| row(i, a)).collect();
        div().col().child(div().mb(r(24.)).text_color(SOFT).max_w(r(520.)).child("Apps that came with Windows or from the Store. You can get any of them back from the Microsoft Store."))
            .child(section("Most people don't need these").child(if junk.is_empty() { div().pt(r(12.)).border_t_1().border_color(LINE).text_color(FAINT).child("None left. Nice and clean.") } else { rows_box().children(junk) }))
            .when(!rest.is_empty(), |d| d.child(section("Everything else").child(rows_box().children(rest))))
    }

    pub fn remove_app(&mut self, a: apps::StoreApp, cx: &mut Context<Self>) {
        self.busy.insert(a.id.clone());
        let id = a.id.clone();
        self.load(cx, move || apps::remove(&id).map_err(|e| format!("{e:#}")), move |me, r, cx| {
            me.busy.remove(&a.id);
            match r {
                Ok(()) => { if let Some(l) = me.store.get_mut() { l.retain(|x| x.id != a.id); } me.toast(format!("{} is gone", a.name), cx); }
                Err(e) => me.fail(format!("{} couldn't be removed: {e}", a.name), cx),
            }
        });
    }
}
