//! The connection, how steady it is, and which address book (DNS) answers fastest.
use crate::{app::*, ui::*};
use futures::{StreamExt, channel::mpsc as stream};
use gpui::{prelude::*, *};
use std::sync::atomic::Ordering;
use vector_core::{plain_error, settings::Settings, system::{net, optimize}};

const PINGS: u32 = 40;

fn verdict(p: &net::Ping) -> (Rgba, &'static str) {
    if p.lost as f64 / p.sent.max(1) as f64 > 0.02 { (BAD, "Some data never arrives. Try a cable, or move closer to the router.") }
    else if p.jitter > 15. { (WARN, "Your connection jumps a lot. Games and calls may stutter. A cable helps most.") }
    else if p.avg > 60. { (WARN, "Steady, but slow to answer. That's usually the distance or your provider.") }
    else { (LIVE, "Fast and steady. Great for games and calls.") }
}

impl Vector {
    fn start_ping(&mut self, cx: &mut Context<Self>) {
        self.ping = Some(Ping { samples: vec![], result: None });
        self.ping_stop = Default::default();
        cx.notify();
        let stop = self.ping_stop.clone();
        let (tx, mut rx) = stream::unbounded();
        std::thread::spawn(move || {
            let t = tx.clone();
            let r = net::ping("1.1.1.1", PINGS, 250, &mut |p| { let _ = t.unbounded_send(Ok(p)); !stop.load(Ordering::Relaxed) });
            let _ = tx.unbounded_send(Err(r.map_err(|e| plain_error(&e))));
        });
        cx.spawn(async move |me, cx| while let Some(m) = rx.next().await {
            let _ = me.update(cx, |me, cx| { if let Some(p) = &mut me.ping { match m { Ok(v) => p.samples.push(v), Err(r) => p.result = Some(r) } } cx.notify(); });
        }).detach();
    }

    fn compare_dns(&mut self, cx: &mut Context<Self>) {
        self.dns = Lazy::Loading;
        cx.notify();
        self.load(cx, net::dns_test, |me, l, _| me.dns = Lazy::Ready(l));
    }

    /// Uses this one from now on, or your own again with None. The choice and the switch under Improvements go together.
    fn use_dns(&mut self, key: Option<&'static str>, name: &'static str, cx: &mut Context<Self>) {
        if self.running() || !self.busy.insert("fast-dns".into()) { return; }
        self.wanted.insert("fast-dns", key.is_some());
        self.flip();
        if let Some(k) = key { self.s.dns = k.into(); }
        cx.notify();
        let again = self.dns.get().is_some();
        self.load(cx, move || {
            // Saved first, because switching it on reads the choice from disk.
            let r = match key { Some(k) => Settings::update(|s| s.dns = k.into()).map(drop).and_then(|_| optimize::set("fast-dns", true)), None => optimize::set("fast-dns", false) };
            (r.map_err(|e| plain_error(&e)), optimize::check("fast-dns"))
        }, move |me, (r, now), cx| {
            me.busy.remove("fast-dns");
            me.wanted.remove("fast-dns");
            me.flip();
            if let (Some(scan), Some(now)) = (me.scan.get_mut(), now) { scan.insert("fast-dns", now); }
            match r {
                Err(e) => me.fail(format!("That didn't work: {e}"), cx),
                Ok(()) => { me.toast(if key.is_some() { format!("{name} is in use") } else { "Your own DNS is back".into() }, cx); if again { me.compare_dns(cx); } }
            }
        });
    }

    pub fn network(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(ad) = self.adapters.get() else { return loading("Looking at your connection") };
        let intro = |t: &'static str| div().pt(r(12.)).border_t_1().border_color(LINE).text_color(SOFT).child(t);
        let conn = if ad.is_empty() { section("Connection").child(note(WARN, "wifi", "You're not connected to a network.")) } else {
            section("Connection").child(rows_box().children(ad.iter().enumerate().map(|(i, a)| {
                let what = match (&a.ssid, a.signal) { (Some(s), Some(q)) => format!("{s}, {q}% signal"), (Some(s), _) => s.clone(), _ => a.name.clone() };
                let rate = if a.speed_mbps >= 1000 { format!("{:.1} Gbit/s", a.speed_mbps as f64 / 1000.) } else { format!("{} Mbit/s", a.speed_mbps) };
                item(("ad", i), 48.).child(icon(if a.kind == "Wi-Fi" { "wifi" } else { "cable" }, 17.).text_color(SOFT)).child(div().medium().flex_none().child(a.kind))
                    .child(div().flex_1().min_w_0().truncate().text_color(SOFT).child(what)).child(div().num().small().text_color(FAINT).child(rate))
            })))
        };

        let going = self.ping.as_ref().is_some_and(|p| p.result.is_none());
        let test = section_with("How steady is it?", if going { button("stop", "Stop").on(act(cx, |me, _| me.ping_stop.store(true, Ordering::Relaxed))) } else { button("ping", "Test").on(act(cx, |me, cx| me.start_ping(cx))) });
        let test = match &self.ping {
            None => test.child(intro("Sends 40 small messages and measures how long each one takes. Low and even is good.")),
            Some(p) => {
                let top = p.samples.iter().flatten().fold(30f64, |a, b| a.max(*b)) * 1.1;
                let bars = div().flex().flex_row().gap(r(3.)).h(r(84.)).pt(r(12.)).border_t_1().border_color(LINE).children((0..PINGS as usize).map(|i| {
                    let (h, c) = match p.samples.get(i) { None => (0.04, LINE_STRONG), Some(None) => (1., fade(BAD, 0.7)), Some(Some(v)) => (((v / top) as f32).clamp(0.05, 1.), ACCENT_SOFT) };
                    div().flex_1().h_full().relative().child(div().absolute().bottom_0().left_0().right_0().rounded(r(2.)).bg(c)
                        .with_spring(("ping", i), SpringAnimation::new(SpringConfig::new(300., 26., 1.)).to(h).from(0.), |d, v| d.h(relative(v.clamp(0., 1.)))))
                }));
                let fact = |k: &'static str, v: String| div().col().child(div().small().text_color(FAINT).child(k)).child(div().num().display(18.).child(v));
                test.child(bars).children(p.result.as_ref().map(|res| match res {
                    Err(e) => div().mt(r(16.)).child(note(BAD, "triangle-alert", format!("The test didn't work: {e}"))),
                    Ok(x) => {
                        let (c, t) = verdict(x);
                        div().col().gap(r(16.)).mt(r(16.))
                            .child(div().row().gap(r(40.)).child(fact("Average", format!("{:.0} ms", x.avg))).child(fact("Slowest", format!("{:.0} ms", x.max))).child(fact("Jumps by", format!("{:.1} ms", x.jitter))).child(fact("Lost", format!("{} of {}", x.lost, x.sent))))
                            .child(note(c, if c == LIVE { "circle-check" } else { "info" }, t))
                    }
                }))
            }
        };

        let busy = matches!(self.dns, Lazy::Loading);
        let dns = section_with("Faster lookups (DNS)", button("dns", "Compare").busy(busy).on(act(cx, Self::compare_dns)));
        let dns = match self.dns.get() {
            None => dns.child(intro("Every website name has to be looked up first. Compare who answers fastest from where you are.")),
            Some(l) => dns.child(rows_box().children(l.iter().enumerate().map(|(i, d)| {
                let offer = net::PROVIDERS.iter().find(|p| p.primary == d.ip).filter(|_| !d.current && d.ms.is_some());
                item(("dns", i), 46.).child(div().medium().child(d.name.clone())).when(i == 0 && d.ms.is_some(), |x| x.child(tag("Fastest", LIVE))).when(d.current, |x| x.child(tag("In use", SOFT)))
                    .child(div().flex_1().text_color(FAINT).num().child(d.ip.clone())).child(div().num().text_color(SOFT).child(d.ms.map_or("No answer".into(), |m| format!("{m:.0} ms"))))
                    .children(offer.map(|p| button(("use-dns", i), "Use").disabled(self.busy.contains("fast-dns")).on(act(cx, |me, cx| me.use_dns(Some(p.key), p.name, cx)))))
            }))),
        };
        // One list for the choice and the switch together.
        let opts: Vec<(Option<&'static str>, &'static str)> = [(None, "Your own"), (Some("auto"), "The fastest one")].into_iter().chain(net::PROVIDERS.iter().map(|p| (Some(p.key), p.name))).collect();
        let at = if self.is_on("fast-dns") { opts.iter().position(|o| o.0 == Some(self.s.dns.as_str())) } else { Some(0) };
        let names = opts.iter().map(|o| o.1.into()).collect();
        // Right under a list, the list already has the line between them.
        let under = if self.dns.get().is_some() { r(-1.) } else { r(14.) };
        let dns = dns.child(div().mt(under).child(setting("Which one to use", "The fastest one is tested right away. Whoever you choose sees the names of the sites you look up.",
            div().row().gap(r(10.)).when(self.busy.contains("fast-dns"), |d| d.child(spinner(15.).text_color(SOFT)))
                .child(select("dns-pick", names, at, pick(cx, move |me, i: usize, cx| { let (k, name) = opts[i]; me.use_dns(k, name, cx) }))))));
        div().col().child(conn).child(test).child(dns)
    }
}
