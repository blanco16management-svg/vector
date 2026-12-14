//! The parts every page is made of: colours, sizes, buttons, switches, rows, menus and charts.
use gpui::{prelude::*, *};
use std::{cell::Cell, collections::VecDeque, rc::Rc, sync::Arc, time::Duration};

// ---------- colours ----------
const fn hex(v: u32, a: f32) -> Rgba { Rgba { r: (v >> 16 & 255) as f32 / 255., g: (v >> 8 & 255) as f32 / 255., b: (v & 255) as f32 / 255., a } }
pub const BG: Rgba = hex(0x08090a, 1.);
pub const PANEL: Rgba = hex(0x0e0f11, 1.);
pub const RAISED: Rgba = hex(0x16181b, 1.);
pub const FLOAT: Rgba = hex(0x17191c, 1.);
pub const HOVER: Rgba = hex(0xffffff, 0.05);
pub const ACTIVE: Rgba = hex(0xffffff, 0.08);
pub const LINE: Rgba = hex(0xffffff, 0.075);
pub const LINE_STRONG: Rgba = hex(0xffffff, 0.14);
pub const TEXT: Rgba = hex(0xf4f5f6, 1.);
pub const SOFT: Rgba = hex(0xa3a8b0, 1.);
pub const FAINT: Rgba = hex(0x7c828c, 1.);
pub const ACCENT: Rgba = hex(0x5e6ad2, 1.);
pub const ACCENT_SOFT: Rgba = hex(0x8a93f8, 1.);
pub const LIVE: Rgba = hex(0x5bd08c, 1.);
pub const WARN: Rgba = hex(0xf0b35a, 1.);
pub const BAD: Rgba = hex(0xf2736b, 1.);
const INK: Rgba = hex(0x0b0c0d, 1.);

pub fn fade(c: Rgba, a: f32) -> Rgba { Rgba { a: c.a * a, ..c } }
fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba { let m = |x: f32, y: f32| x + (y - x) * t; Rgba { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: m(a.a, b.a) } }

/// Design pixels. They follow the text size from Settings, so the whole window scales together.
pub fn r(v: f32) -> Rems { rems(v / 16.) }
/// Corner sizes. Something inside another rounded thing gets that size minus the space between them, so the curves run side by side.
/// `overflow_hidden` only cuts to a straight box: anything painted in a corner needs its own rounding or space around it.
pub const CARD: f32 = 12.;
pub const CONTROL: f32 = 8.;
pub const SMALL: f32 = 6.;
const SNAPPY: SpringConfig = SpringConfig::new(520., 40., 1.);
pub fn ms(v: u64) -> Duration { Duration::from_millis(v) }

pub type Click = Rc<dyn Fn(&mut Window, &mut App)>;

// ---------- text ----------
pub trait Looks: Styled + Sized {
    fn num(self) -> Self { self.font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)]))) }
    fn medium(self) -> Self { self.font_weight(FontWeight::MEDIUM) }
    fn strong(self) -> Self { self.font_weight(FontWeight::SEMIBOLD) }
    fn display(self, size: f32) -> Self { self.font_family("Vector Inter Display").font_weight(FontWeight::NORMAL).text_size(r(size)).line_height(relative(1.2)) }
    fn small(self) -> Self { self.text_size(r(12.)).line_height(r(18.)) }
    fn row(self) -> Self { self.flex().flex_row().items_center() }
    fn col(self) -> Self { self.flex().flex_col() }
}
impl<T: Styled> Looks for T {}

pub fn icon(name: &str, size: f32) -> Svg { svg().path(format!("icons/{name}.svg")).size(r(size)).flex_none() }
pub fn spinner(size: f32) -> Svg { icon("loader-circle", size).with_timed_transformation(TimedTransformation::rotation(ms(900), Transformation::default())) }
pub fn logo(size: f32) -> Img { img(if size <= 32. { "logo-64.png" } else { "logo-256.png" }).size(r(size)).flex_none() }

pub fn dot(color: Rgba) -> Div {
    div().size(r(13.)).rounded_full().bg(fade(color, 0.18)).flex_none().row().justify_center().child(div().size(r(7.)).rounded_full().bg(color))
}

// ---------- buttons ----------
#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Primary, Plain, Ghost, Danger }

#[derive(IntoElement)]
pub struct Button { id: ElementId, label: SharedString, icon: Option<&'static str>, kind: Kind, big: bool, disabled: bool, busy: bool, tip: Option<SharedString>, on: Option<Click> }

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button { id: id.into(), label: label.into(), icon: None, kind: Kind::Plain, big: false, disabled: false, busy: false, tip: None, on: None }
}
/// Only an icon. The label is read by screen readers and shown as a tooltip.
pub fn icon_button(id: impl Into<ElementId>, icon: &'static str, label: impl Into<SharedString>) -> Button {
    let l: SharedString = label.into();
    Button { tip: Some(l.clone()), ..button(id, "").icon(icon).kind(Kind::Ghost) }
}
impl Button {
    pub fn icon(mut self, i: &'static str) -> Self { self.icon = Some(i); self }
    pub fn kind(mut self, k: Kind) -> Self { self.kind = k; self }
    pub fn primary(self) -> Self { self.kind(Kind::Primary) }
    pub fn ghost(self) -> Self { self.kind(Kind::Ghost) }
    pub fn danger(self) -> Self { self.kind(Kind::Danger) }
    pub fn big(mut self) -> Self { self.big = true; self }
    pub fn disabled(mut self, d: bool) -> Self { self.disabled = d; self }
    pub fn busy(mut self, b: bool) -> Self { self.busy = b; self }
    pub fn on(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self { self.on = Some(Rc::new(f)); self }
}
impl RenderOnce for Button {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let off = self.disabled || self.busy;
        let only_icon = self.label.is_empty();
        let (bg, over, fg, line) = match self.kind {
            Kind::Primary => (hex(0xeceef0, 1.), hex(0xffffff, 1.), INK, hex(0, 0.)),
            Kind::Plain => (HOVER, hex(0xffffff, 0.09), TEXT, LINE),
            Kind::Ghost => (hex(0xffffff, 0.), HOVER, SOFT, hex(0, 0.)),
            Kind::Danger => (hex(0xf2736b, 0.), hex(0xf2736b, 0.1), BAD, hex(0xf2736b, 0.25)),
        };
        let ghost = self.kind == Kind::Ghost;
        let size = if self.big { 17. } else { 15. };
        div().id(self.id).role(Role::Button).aria_label(if only_icon { self.tip.clone().unwrap_or_default() } else { self.label.clone() })
            .row().justify_center().gap(r(7.)).flex_none().h(r(if self.big { 38. } else if only_icon { 28. } else { 30. }))
            .when(only_icon, |d| d.w(r(28.))).when(!only_icon, |d| d.px(r(if self.big { 18. } else { 12. })))
            .rounded(r(CONTROL)).border_1().border_color(line).bg(bg).text_color(fg).medium().whitespace_nowrap()
            .when(self.big, |d| d.text_size(r(14.)))
            .when(off, |d| d.opacity(if self.busy { 0.75 } else { 0.4 }))
            .when(!off, |d| d.hover(move |s| { let s = s.bg(over); if ghost { s.text_color(TEXT) } else { s } }).active(|s| s.opacity(0.8)))
            .tab_index(0).focus_visible(|s| s.border_color(hex(0xffffff, 0.55)))
            .children(if self.busy { Some(spinner(size).text_color(fg)) } else { self.icon.map(|i| icon(i, size).text_color(fg)) })
            .when(!only_icon, |d| d.child(self.label))
            .when_some(self.tip, |d, t| d.tooltip(move |_, cx| cx.new(|_| Tip(t.clone())).into()))
            .when_some(self.on.filter(|_| !off), |d, f| d.on_click(move |_, w, cx| { cx.stop_propagation(); f(w, cx) }))
    }
}

pub struct Tip(pub SharedString);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pt(r(6.)).child(div().max_w(r(280.)).px(r(8.)).py(r(4.)).rounded(r(SMALL)).bg(hex(0x212427, 1.)).border_1().border_color(LINE_STRONG).text_color(TEXT).font_family("Vector Inter").small()
            .shadow(vec![BoxShadow::new(px(0.), px(6.), hsla(0., 0., 0., 0.4)).blur_radius(px(18.))]).child(self.0.clone()))
    }
}

// ---------- switch, choices, slider, menu ----------
pub fn switch(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, set: impl Fn(bool, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let id: ElementId = id.into();
    div().id(id.clone()).role(Role::Switch).aria_label(label).aria_toggled(if on { Toggled::True } else { Toggled::False }).flex_none().rounded_full().tab_index(0)
        .border_1().border_color(hex(0, 0.)).focus_visible(|s| s.border_color(hex(0xffffff, 0.55))).p(px(1.))
        .on_click(move |_, w, cx| { cx.stop_propagation(); set(!on, w, cx) })
        .child(div().w(r(34.)).h(r(20.)).rounded_full().relative().with_spring((id, "knob"), SpringAnimation::new(SNAPPY).to(on as u8 as f32), |d, v| {
            let v = v.clamp(0., 1.);
            d.bg(mix(LINE_STRONG, ACCENT, v)).child(div().absolute().top(r(2.)).left(r(2. + 14. * v)).size(r(16.)).rounded_full().bg(hex(0xffffff, 1.)))
        }))
}

/// A row of choices with a pill that slides to the picked one.
pub fn segmented(id: impl Into<ElementId>, options: &[&str], picked: usize, set: impl Fn(usize, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let id: ElementId = id.into();
    let n = options.len().max(1) as f32;
    let width = options.iter().map(|o| o.chars().count()).max().unwrap_or(1) as f32 * 7.2 + 26.;
    let set = Rc::new(set);
    let name = id.to_string();
    div().id(id.clone()).role(Role::RadioGroup).relative().flex_none().row().p(r(2.)).rounded(r(CONTROL)).bg(HOVER)
        .child(div().absolute().inset(r(2.)).child(div().absolute().top_0().bottom_0().w(relative(1. / n)).rounded(r(SMALL)).bg(hex(0xffffff, 0.1))
            .with_spring((id, "pill"), SpringAnimation::new(SNAPPY).to(picked as f32), move |d, v| d.left(relative(v / n)))))
        .children(options.iter().enumerate().map(|(i, o)| {
            let set = set.clone();
            div().id(SharedString::from(format!("{name}-{i}"))).role(Role::RadioButton).aria_label(o.to_string()).aria_toggled(if i == picked { Toggled::True } else { Toggled::False }).tab_index(0)
                .w(r(width)).h(r(26.)).row().justify_center().rounded(r(SMALL)).relative().medium().text_color(if i == picked { TEXT } else { SOFT })
                .border_1().border_color(hex(0, 0.)).focus_visible(|s| s.border_color(hex(0xffffff, 0.55)))
                .when(i != picked, |d| d.hover(|s| s.text_color(TEXT)))
                .on_click(move |_, w, cx| set(i, w, cx)).child(o.to_string())
        }))
}

struct Grab(ElementId);
struct Nothing;
impl Render for Nothing { fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { Empty } }

pub fn slider(id: impl Into<ElementId>, label: impl Into<SharedString>, value: u32, range: std::ops::RangeInclusive<u32>, step: u32, unit: &str, set: impl Fn(u32, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let id: ElementId = id.into();
    let (lo, hi) = (*range.start(), *range.end());
    let part = value.saturating_sub(lo) as f32 / (hi - lo).max(1) as f32;
    let part = part.min(1.);
    let at = move |x: Pixels, b: Bounds<Pixels>| { let f = ((x - b.left()) / b.size.width).clamp(0., 1.); lo + ((f * (hi - lo) as f32) / step as f32).round() as u32 * step };
    let set = Rc::new(set);
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let (b1, b2, s1, s2, s3, me) = (bounds.clone(), bounds, set.clone(), set.clone(), set, id.clone());
    div().row().gap(r(14.)).flex_none()
        .child(div().num().text_color(SOFT).w(r(52.)).text_right().child(format!("{value}{unit}")))
        .child(div().id(id.clone()).role(Role::Slider).aria_label(label).aria_numeric_value(value as f64).aria_min_numeric_value(lo as f64).aria_max_numeric_value(hi as f64).tab_index(0)
            .w(r(160.)).h(r(24.)).relative().row().rounded(r(SMALL)).focus_visible(|s| s.bg(HOVER))
            .on_mouse_down(MouseButton::Left, move |e, w, cx| { let v = at(e.position.x, b1.get()); if v != value { s1(v, w, cx) } })
            .on_drag(Grab(id), |_, _, _, cx| cx.new(|_| Nothing))
            .on_drag_move::<Grab>(move |e, w, cx| { if e.drag(cx).0 == me { let v = at(e.event.position.x, e.bounds); if v != value { s2(v, w, cx) } } })
            .on_key_down(move |e, w, cx| { let v = match e.keystroke.key.as_str() { "left" | "down" => value.saturating_sub(step).max(lo), "right" | "up" => (value + step).min(hi), _ => return }; cx.stop_propagation(); if v != value { s3(v, w, cx) } })
            .child(canvas(move |b, _, _| b2.set(b), |_, _, _, _| {}).absolute().size_full())
            .child(div().w_full().h(r(4.)).rounded_full().bg(LINE_STRONG).child(div().h_full().w(relative(part)).rounded_full().bg(ACCENT_SOFT)))
            .child(div().absolute().left(relative(part)).ml(r(-7. * 2. * part)).size(r(14.)).rounded_full().bg(hex(0xffffff, 1.))
                .shadow(vec![BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.5)).blur_radius(px(4.))])))
}

/// A button that opens a list to pick from.
#[derive(IntoElement)]
pub struct Select { id: ElementId, options: Vec<SharedString>, picked: Option<usize>, empty: SharedString, set: Rc<dyn Fn(usize, &mut Window, &mut App)> }
pub fn select(id: impl Into<ElementId>, options: Vec<SharedString>, picked: Option<usize>, set: impl Fn(usize, &mut Window, &mut App) + 'static) -> Select {
    Select { id: id.into(), options, picked, empty: "Choose".into(), set: Rc::new(set) }
}
impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state((self.id.clone(), "open"), cx, |_, _| false);
        let is_open = *open.read(cx);
        let (o1, o2) = (open.clone(), open.clone());
        let label = self.picked.and_then(|i| self.options.get(i)).cloned().unwrap_or(self.empty);
        let name = self.id.to_string();
        div().id(self.id.clone()).role(Role::ComboBox).aria_label(label.clone()).aria_expanded(is_open).tab_index(0).relative().flex_none()
            .row().gap(r(8.)).h(r(30.)).pl(r(12.)).pr(r(8.)).rounded(r(CONTROL)).border_1().border_color(LINE).bg(HOVER).medium().hover(|s| s.bg(hex(0xffffff, 0.09)))
            .focus_visible(|s| s.border_color(hex(0xffffff, 0.55)))
            .on_click(move |_, _, cx| o1.update(cx, |o, cx| { *o = !*o; cx.notify(); }))
            .child(div().max_w(r(260.)).truncate().child(label)).child(icon("chevron-down", 14.).text_color(FAINT))
            .when(is_open, |d| d.child(deferred(anchored().anchor(Anchor::TopRight).snap_to_window_with_margin(px(8.)).child(
                popover().id((self.id, "menu")).mt(r(34.)).ml(r(12.)).min_w(r(170.)).max_h(r(320.)).overflow_y_scroll()
                    .on_mouse_down_out(move |_, _, cx| o2.update(cx, |o, cx| { *o = false; cx.notify(); }))
                    .children(self.options.into_iter().enumerate().map(|(i, o)| {
                        let (set, open) = (self.set.clone(), open.clone());
                        menu_row(SharedString::from(format!("{name}-{i}")), o, Some(i) == self.picked).on_click(move |_, w, cx| { cx.stop_propagation(); open.update(cx, |o, cx| { *o = false; cx.notify(); }); set(i, w, cx) })
                    })),
            )).with_priority(2)))
    }
}
pub fn popover() -> Div {
    div().occlude().col().p(r(4.)).rounded(r(SMALL + 4.)).bg(FLOAT).border_1().border_color(LINE_STRONG).text_color(TEXT).shadow(vec![BoxShadow::new(px(0.), px(12.), hsla(0., 0., 0., 0.5)).blur_radius(px(36.))])
}
fn menu_row(id: SharedString, label: SharedString, picked: bool) -> Stateful<Div> {
    div().id(id).role(Role::MenuItem).row().gap(r(16.)).justify_between().h(r(30.)).px(r(9.)).rounded(r(SMALL)).whitespace_nowrap().hover(|s| s.bg(ACTIVE)).child(label)
        .child(icon("check", 14.).text_color(if picked { TEXT } else { hex(0, 0.) }))
}

// ---------- layout ----------
/// A titled block with lines between its rows.
pub fn section(title: impl Into<SharedString>) -> Div { div().col().mb(r(34.)).child(div().row().min_h(r(30.)).mb(r(6.)).display(14.5).child(title.into())) }
pub fn section_with(title: impl Into<SharedString>, right: impl IntoElement) -> Div {
    div().col().mb(r(34.)).child(div().row().justify_between().min_h(r(30.)).mb(r(6.)).child(div().display(14.5).child(title.into())).child(right))
}
/// Title and explanation on the left, one control on the right.
pub fn setting(title: impl Into<SharedString>, about: impl Into<SharedString>, control: impl IntoElement) -> Div {
    let about: SharedString = about.into();
    div().row().justify_between().gap(r(24.)).min_h(r(58.)).py(r(11.)).border_t_1().border_color(LINE)
        .child(div().col().flex_1().min_w_0().child(div().medium().child(title.into())).when(!about.is_empty(), |d| d.child(div().max_w(r(460.)).text_color(SOFT).child(about))))
        .child(control)
}
pub fn item(id: impl Into<ElementId>, height: f32) -> Stateful<Div> { div().id(id).row().gap(r(12.)).w_full().min_h(r(height)).py(r(6.)).border_b_1().border_color(LINE) }
pub fn rows_box() -> Div { div().col().border_t_1().border_color(LINE) }
pub fn tag(text: impl Into<SharedString>, color: Rgba) -> Div { div().flex_none().px(r(6.)).h(r(18.)).row().rounded(r(SMALL)).bg(fade(color, 0.12)).text_color(color).text_size(r(11.)).medium().child(text.into()) }

pub fn note(color: Rgba, icon_name: &str, text: impl Into<SharedString>) -> Div {
    div().row().items_start().gap(r(10.)).px(r(13.)).py(r(11.)).rounded(r(CONTROL)).bg(fade(color, 0.08)).text_color(mix(color, TEXT, 0.35)).child(icon(icon_name, 15.).mt(r(2.)).text_color(color)).child(div().flex_1().min_w_0().child(text.into()))
}

pub fn empty(icon_name: &str, title: impl Into<SharedString>, text: impl Into<SharedString>) -> Div {
    div().col().items_center().gap(r(8.)).py(r(72.)).px(r(20.)).text_center()
        .child(icon(icon_name, 26.).text_color(FAINT).mb(r(4.))).child(div().display(17.).child(title.into())).child(div().text_color(SOFT).max_w(r(380.)).child(text.into()))
}
pub fn loading(text: impl Into<SharedString>) -> Div { div().row().justify_center().gap(r(10.)).py(r(72.)).text_color(SOFT).child(spinner(16.).text_color(SOFT)).child(text.into()) }

/// A thin bar that glides to its new value.
pub fn bar(id: impl Into<ElementId>, part: f32, color: Rgba) -> impl IntoElement {
    div().w_full().h(r(4.)).rounded_full().overflow_hidden().bg(hex(0xffffff, 0.1))
        .child(div().h_full().rounded_full().bg(color).with_spring(id, SpringAnimation::new(SpringConfig::new(90., 19., 1.)).to(part.clamp(0., 1.)).from(0.), |d, v| d.w(relative(v.clamp(0., 1.)))))
}

/// A line chart of the last samples, newest at the right. `top` is the value at the upper edge.
pub fn chart(values: &VecDeque<f32>, slots: usize, top: f32, color: Rgba) -> impl IntoElement {
    let v: Vec<f32> = values.iter().copied().collect();
    // Right after opening there's little to show, so the line starts out stretched over the whole width.
    let slots = slots.min(v.len().max(8));
    canvas(|_, _, _| {}, move |b, _, w, _| {
        if v.len() < 2 { return; }
        let (left, bottom, width, height) = (b.left(), b.bottom(), b.size.width, b.size.height - px(2.));
        let step = width / (slots.max(2) - 1) as f32;
        let skip = slots.saturating_sub(v.len());
        let at = |i: usize| point(left + step * (i + skip) as f32, bottom - px(1.) - height * (v[i] / top.max(0.001)).clamp(0., 1.));
        let trace = |p: &mut PathBuilder| for i in 1..v.len() { let (a, z) = (at(i - 1), at(i)); let mid = (a.x + z.x) / 2.; p.cubic_bezier_to(z, point(mid, a.y), point(mid, z.y)); };
        let mut fill = PathBuilder::fill();
        fill.move_to(point(at(0).x, bottom)); fill.line_to(at(0)); trace(&mut fill); fill.line_to(point(at(v.len() - 1).x, bottom)); fill.close();
        if let Ok(p) = fill.build() { w.paint_path(p, linear_gradient(180., linear_color_stop(fade(color, 0.22), 0.), linear_color_stop(fade(color, 0.), 1.))); }
        let mut line = PathBuilder::stroke(px(1.5));
        line.move_to(at(0)); trace(&mut line);
        if let Ok(p) = line.build() { w.paint_path(p, color); }
    }).size_full()
}

/// Fades and lifts something in when it first appears.
pub fn rise<E: Styled + IntoElement + 'static>(id: impl Into<ElementId>, el: E, time: u64) -> AnimationElement<E> {
    el.with_animation(id, Animation::new(ms(time)).with_easing(ease_out_quint()), |e, t| e.opacity(t).relative().top(px(8. * (1. - t))))
}

/// A page that scrolls, with a thin bar on the right that shows where you are.
pub fn scroller(id: &'static str, handle: &ScrollHandle, content: impl IntoElement) -> impl IntoElement {
    let h = handle.clone();
    div().relative().flex_1().min_h_0().w_full()
        .child(div().id(id).size_full().overflow_y_scroll().track_scroll(handle).child(content))
        .child(canvas(|_, _, _| {}, move |b, _, w, _| {
            let (max, view) = (h.max_offset().y, h.bounds().size.height);
            if max <= px(1.) || view <= px(0.) { return; }
            let len = (view * (view / (view + max))).max(px(30.));
            let y = (view - len - px(6.)) * (-h.offset().y / max).clamp(0., 1.);
            w.paint_quad(quad(Bounds::new(point(b.right() - px(7.), b.top() + px(3.) + y), size(px(4.), len)), px(2.), LINE_STRONG, px(0.), hex(0, 0.), BorderStyle::default()));
        }).absolute().top_0().right_0().w(px(8.)).h_full())
}

pub fn bytes(b: u64) -> String { vector_core::engine::maintenance::bytes(b) }
pub fn count(n: usize, one: &str, many: &str) -> String { format!("{n} {}", if n == 1 { one } else { many }) }
