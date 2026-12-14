//! Everything the PC is doing, live.
use crate::{app::*, ui::*};
use gpui::{prelude::*, *};

fn speed(b: f64) -> String { if b < 1000. { "0 KB/s".into() } else { format!("{}/s", bytes(b as u64)) } }

impl Vector {
    fn graph(&self, title: &'static str, value: String, lines: &[(&'static str, Rgba)], top: Option<f32>, read: fn(&[f32]) -> String, facts: Vec<(&'static str, String)>) -> Div {
        let numbers: Vec<_> = lines.iter().filter_map(|(k, _)| self.hist.get(k).cloned()).collect();
        let top = top.unwrap_or_else(|| lines.iter().filter_map(|(k, _)| self.hist.get(k)).flatten().fold(100_000f32, |a, b| a.max(*b)) * 1.15);
        div().col().min_w_0().rounded(r(CARD)).border_1().border_color(LINE).bg(RAISED)
            .child(div().row().justify_between().gap(r(12.)).px(r(16.)).pt(r(14.)).child(div().medium().text_color(SOFT).truncate().child(title)).child(div().num().display(20.).flex_none().child(value)))
            .child(div().id(title).on_mouse_move(|_, w, _| w.refresh()).on_hover(|_, w, _| w.refresh()).relative().h(r(110.)).mx(r(16.)).mt(r(8.)).mb(r(14.)).children(lines.iter().filter_map(|(k, c)| self.hist.get(k).map(|h| div().absolute().inset_0().child(chart(h, SLOTS, top, *c))))).child(readout(numbers, SLOTS, top, read)))
            .child(div().row().flex_wrap().gap_x(r(20.)).px(r(16.)).py(r(10.)).border_t_1().border_color(LINE).small().children(facts.into_iter().map(|(k, v)| div().row().gap(r(6.)).child(div().text_color(FAINT).child(k)).child(div().num().text_color(SOFT).child(v)))))
    }

    pub fn monitor(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.sample;
        let part = |v: &[f32]| format!("{:.0}%", v[0]);
        let rate = |v: &[f32]| if v.len() == 2 { format!("{} down, {} up", speed(v[0] as f64), speed(v[1] as f64)) } else { speed(v[0] as f64) };
        let mut cpu = vec![];
        if s.cpu_mhz > 0. { cpu.push(("Speed", format!("{:.2} GHz", s.cpu_mhz / 1000.))); }
        if let Some(t) = s.cpu_temp { cpu.push(("Temperature", format!("{t:.0}°"))); }
        if s.cpu_limit < 99. { cpu.push(("Held back to", format!("{:.0}%", s.cpu_limit))); }
        let mut cards = vec![
            self.graph("Processor", format!("{:.0}%", s.cpu), &[("cpu", ACCENT_SOFT)], Some(100.), part, cpu),
            self.graph("Memory", format!("{:.0}%", s.mem_pct()), &[("mem", ACCENT_SOFT)], Some(100.), part, vec![("In use", bytes(s.mem_used)), ("Free", bytes(s.mem_total.saturating_sub(s.mem_used)))]),
        ];
        if let Some(g) = s.gpu() {
            let mut f = vec![("Card", g.name.replace("(R)", "").replace("NVIDIA GeForce ", "").replace("AMD ", ""))];
            if let Some(t) = g.temp { f.push(("Temperature", format!("{t:.0}°"))); }
            if let Some(v) = g.fan { f.push(("Fan", format!("{v} rpm"))); }
            if g.vram_used > 0 { f.push(("Memory", if g.vram_total > 512 << 20 { format!("{} of {}", bytes(g.vram_used), bytes(g.vram_total)) } else { bytes(g.vram_used) })); }
            cards.push(self.graph("Graphics", format!("{:.0}%", g.load), &[("gpu", ACCENT_SOFT)], Some(100.), part, f));
        }
        cards.push(self.graph("Drive", speed(s.disk_read + s.disk_write), &[("disk", ACCENT_SOFT)], None, rate, vec![("Read", speed(s.disk_read)), ("Write", speed(s.disk_write)), ("Busy", format!("{:.0}%", s.disk_active))]));
        cards.push(self.graph("Network", speed(s.net_down), &[("down", ACCENT_SOFT), ("up", LIVE)], None, rate, vec![("Down", speed(s.net_down)), ("Up", speed(s.net_up))]));
        let last = if cards.len() % 2 == 1 { cards.len() - 1 } else { usize::MAX };
        let pc = self.info.as_ref().map(|i| {
            let mut v = vec![("Model", i.model.clone()), ("Processor", i.cpu.clone()), ("Graphics", i.gpus.join(", ")), ("Memory", format!("{} GB", i.memory_gb)),
                ("Drive", format!("{} free of {}", bytes(i.disk_free), bytes(i.disk_total))), ("Windows", i.windows.clone())];
            if let Some(b) = s.battery { v.push(("Battery", format!("{b}%{}", if s.on_battery { "" } else { ", plugged in" }))); }
            let specs = v.iter().filter(|x| !x.1.is_empty()).map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\r\n");
            let copy = button("copy", "Copy").ghost().icon("copy").on(act(cx, move |me, cx| { cx.write_to_clipboard(ClipboardItem::new_string(specs.clone())); me.toast("Copied. Paste it anywhere.", cx); }));
            section_with("This PC", copy).child(rows_box().children(v.into_iter().filter(|x| !x.1.is_empty()).enumerate().map(|(n, (k, v))|
                item(("pc", n), 42.).child(div().w(r(130.)).flex_none().text_color(FAINT).child(k)).child(div().flex_1().min_w_0().child(v)))))
        });
        div().col()
            .child(div().grid().grid_cols(2).gap(r(14.)).mb(r(34.)).children(cards.into_iter().enumerate().map(|(i, c)| if i == last { c.col_span(2) } else { c })))
            .children(pc)
    }
}
