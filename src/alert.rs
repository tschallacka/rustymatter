//! On-screen alert for new messages (DESIGN.md §5.10): while Rustymatter has no focus, a small
//! window above everything else on every monitor. Unlike a macOS banner it stays until Rustymatter
//! gets the focus back; a click on it does that.
//!
//! `notify::post_arrived` decides whether a message counts and calls [`push`]; the alert goes when
//! one of the app's own windows becomes active. Messages are grouped per conversation, so the alert
//! never grows beyond [`ROWS`] rows. There is no timer: windows open, move and close on events.

use crate::notify::{Decision, OpenRequest};
use crate::settings::{AlertPlace, settings};
use crate::theme::{color, palette};
use crate::ui::{Ic, icon};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{ActiveTheme as _, Root, h_flex, v_flex};

/// Other platforms can't place a window above all others on every monitor (Wayland), or keep
/// their own notifications on screen already.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

const WIDTH: f32 = 380.;
/// Distance to the edges of the screen, the menu bar and the Dock.
const MARGIN: f32 = 14.;
/// Conversations shown; more are counted below them.
const ROWS: usize = 4;

/// The unseen messages of one conversation.
#[derive(Debug, Clone, PartialEq)]
struct Conversation {
    server_id: String,
    latest: Decision,
    count: usize,
}

/// What the alert says, the latest conversation first.
#[derive(Default)]
struct Alerts(Vec<Conversation>);

impl Global for Alerts {}

/// The alert's windows. Apart from [`Alerts`], so that moving a window doesn't redraw its text.
#[derive(Default)]
struct AlertWindows {
    open: Vec<(DisplayId, WindowHandle<AlertCard>)>,
    syncing: bool,
    /// Something changed during a sync: do another one.
    stale: bool,
}

impl Global for AlertWindows {}

pub fn init(cx: &mut App) {
    cx.set_global(Alerts::default());
    cx.set_global(AlertWindows::default());
    cx.observe_new::<Root>(|_, window, cx| {
        if let Some(window) = window {
            clear_on_focus(window, cx);
        }
    })
    .detach();
    // A monitor was connected, removed or rearranged while an alert is up.
    cx.observe_displays(|_, cx| {
        if !cx.global::<Alerts>().0.is_empty() {
            sync(cx);
        }
    })
    .detach();
}

/// Whether a message that arrives now belongs in the alert instead of in a macOS banner.
pub fn wanted(cx: &App) -> bool {
    // AppKit has no main window while another app is in front.
    SUPPORTED && cx.has_global::<Alerts>() && settings(cx).alert != AlertPlace::Off && cx.active_window().is_none()
}

pub fn push(server_id: &str, message: Decision, cx: &mut App) {
    add(&mut cx.global_mut::<Alerts>().0, server_id, message);
    sync(cx);
}

/// Closes the alert when `window` gets the focus. Every window with a `Root` does it already.
pub fn clear_on_focus<T: 'static>(window: &mut Window, cx: &mut Context<T>) {
    cx.observe_window_activation(window, |_, window, cx| {
        if window.is_window_active() {
            clear(cx);
        }
    })
    .detach();
}

/// Rustymatter has the focus: nothing left to tell.
fn clear(cx: &mut App) {
    if cx.try_global::<Alerts>().is_some_and(|a| !a.0.is_empty()) {
        cx.global_mut::<Alerts>().0.clear();
        sync(cx);
    }
}

fn add(list: &mut Vec<Conversation>, server_id: &str, latest: Decision) {
    let known = list.iter().position(|c| c.server_id == server_id && c.latest.channel_id == latest.channel_id);
    let before = known.map_or(0, |ix| list.remove(ix).count);
    list.insert(0, Conversation { server_id: server_id.into(), latest, count: before + 1 });
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// Where the alert goes on a screen with this usable area.
fn bounds_on(area: Bounds<Pixels>, height: Pixels, place: AlertPlace) -> Bounds<Pixels> {
    let margin = px(MARGIN);
    let size = size(px(WIDTH).min(area.size.width - margin * 2.), height.min(area.size.height - margin * 2.));
    let x = match place {
        AlertPlace::TopCenter => area.center().x - size.width / 2.,
        _ => area.right() - margin - size.width,
    };
    let y = match place {
        AlertPlace::RightCenter => area.center().y - size.height / 2.,
        _ => area.top() + margin,
    };
    Bounds::new(point(x, y), size)
}

/// Brings the windows in line with [`Alerts`] and the monitors. One run at a time: opening a window
/// takes a moment, and a second run meanwhile would open it twice.
fn sync(cx: &mut App) {
    let windows = cx.global_mut::<AlertWindows>();
    windows.stale = windows.syncing;
    if windows.syncing {
        return;
    }
    windows.syncing = true;
    cx.spawn(async move |cx| {
        loop {
            cx.update(|cx| cx.global_mut::<AlertWindows>().stale = false);
            sync_once(cx).await;
            let again = cx.update(|cx| {
                let windows = cx.global_mut::<AlertWindows>();
                windows.syncing = windows.stale;
                windows.stale
            });
            if !again {
                return;
            }
        }
    })
    .detach();
}

async fn sync_once(cx: &mut AsyncApp) {
    let missing: Vec<DisplayId> = cx.update(|cx| {
        let displays: Vec<DisplayId> =
            if cx.global::<Alerts>().0.is_empty() { Vec::new() } else { cx.displays().iter().map(|d| d.id()).collect() };
        let open = std::mem::take(&mut cx.global_mut::<AlertWindows>().open);
        let (keep, close): (Vec<_>, Vec<_>) = open.into_iter().partition(|(id, _)| displays.contains(id));
        let missing = displays.into_iter().filter(|id| keep.iter().all(|(k, _)| k != id)).collect();
        cx.global_mut::<AlertWindows>().open = keep;
        for (_, window) in close {
            window.update(cx, |_, window, _| window.remove_window()).ok();
        }
        missing
    });
    for id in missing {
        let opening = cx.update(|cx| {
            let place = placed(id, px(60.), cx)?;
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(place)),
                titlebar: None,
                focus: false,
                // `platform::show` does, once the height is known.
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                display_id: Some(id),
                ..Default::default()
            };
            Some(cx.open_window(options, |_, cx| cx.new(AlertCard::new)))
        });
        let Some(opening) = opening else { continue };
        match opening.await {
            Ok(window) => cx.update(|cx| cx.global_mut::<AlertWindows>().open.push((id, window))),
            Err(e) => log::warn!("alert window: {e:#}"),
        }
    }
    // Outside of `update`: AppKit calls back into GPUI when a window changes size.
    #[cfg(target_os = "macos")]
    for (view, bounds) in cx.update(native_views) {
        platform::show(view, bounds);
    }
}

fn placed(id: DisplayId, height: Pixels, cx: &App) -> Option<Bounds<Pixels>> {
    let area = cx.find_display(id)?.visible_bounds();
    Some(bounds_on(area, height, settings(cx).alert))
}

/// The NSView and the place on its screen of every open alert.
#[cfg(target_os = "macos")]
fn native_views(cx: &mut App) -> Vec<(usize, Bounds<Pixels>)> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let open = cx.global::<AlertWindows>().open.clone();
    open.into_iter()
        .filter_map(|(id, window)| {
            let (view, height) = window
                .update(cx, |card, window, _| match HasWindowHandle::window_handle(window).ok()?.as_raw() {
                    RawWindowHandle::AppKit(h) => Some((h.ns_view.as_ptr() as usize, card.height)),
                    _ => None,
                })
                .ok()??;
            Some((view, placed(id, height, cx)?))
        })
        .collect()
}

/// A click: to the message, or just to Rustymatter as it was left.
fn open(request: Option<OpenRequest>, cx: &mut App) {
    if let Some(request) = request {
        crate::notify::open(request, cx);
        return;
    }
    cx.activate(true);
    let main = cx.windows().into_iter().find(|w| w.downcast::<AlertCard>().is_none());
    if let Some(main) = main {
        main.update(cx, |_, window, _| window.activate_window()).ok();
    }
}

/// For `devdrive`: the size of every alert window, and a click in the first one.
pub fn window_sizes(cx: &mut App) -> Vec<Size<Pixels>> {
    let open = cx.try_global::<AlertWindows>().map(|w| w.open.clone()).unwrap_or_default();
    open.iter().filter_map(|(_, w)| w.update(cx, |_, window, _| window.viewport_size()).ok()).collect()
}

pub fn first_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<AlertWindows>()?.open.first().map(|(_, w)| (*w).into())
}

struct AlertCard {
    /// Height of the content, as last drawn. Differs a little between monitors: it is rounded to
    /// their pixels.
    height: Pixels,
    _alerts: Subscription,
}

impl AlertCard {
    fn new(cx: &mut Context<Self>) -> Self {
        Self { height: px(60.), _alerts: cx.observe_global::<Alerts>(|_, cx| cx.notify()) }
    }

    /// The window is as high as its content.
    fn drawn(&mut self, height: Pixels, cx: &mut Context<Self>) {
        if self.height != height && !cx.global::<Alerts>().0.is_empty() {
            self.height = height;
            sync(cx);
        }
    }
}

impl Render for AlertCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = cx.entity();
        let list = &cx.global::<Alerts>().0;
        let total: usize = list.iter().map(|c| c.count).sum();
        let more = list.len().saturating_sub(ROWS);
        let rows: Vec<Stateful<Div>> = list.iter().take(ROWS).enumerate().map(|(ix, c)| row(ix, c)).collect();
        let content = v_flex()
            .relative()
            .w_full()
            .p_2()
            .gap_0p5()
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .text_size(px(12.5))
                    .text_color(color(palette::MUTED))
                    .child(icon(Ic::Thread).size_4().text_color(color(palette::ACCENT)))
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).text_color(color(palette::ACCENT)).child(plural(total, "new message", "new messages")))
                    .child("Rustymatter"),
            )
            .children(rows)
            .when(more > 0, |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(12.5))
                        .text_color(color(palette::MUTED))
                        .child(format!("and {}", plural(more, "other conversation", "other conversations"))),
                )
            })
            .child(
                canvas(
                    move |bounds, _, cx| card.update(cx, |card, cx| card.drawn(bounds.size.height.ceil(), cx)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        div()
            .id("alert")
            .size_full()
            .overflow_hidden()
            .cursor_pointer()
            .bg(color(palette::POPOVER))
            .font_family(cx.theme().font_family.clone())
            .text_color(color(palette::TEXT))
            .on_click(|_, _, cx| open(None, cx))
            .child(content)
    }
}

fn row(ix: usize, c: &Conversation) -> Stateful<Div> {
    let request = OpenRequest { server_id: c.server_id.clone(), channel_id: c.latest.channel_id.clone(), post_id: c.latest.post_id.clone() };
    v_flex()
        .id(ix)
        .px_2()
        .py_1p5()
        .rounded(px(6.))
        .hover(|s| s.bg(color(palette::HOVER)))
        .child(
            h_flex()
                .gap_1p5()
                .text_size(px(14.))
                .child(div().flex_shrink_0().max_w(px(220.)).truncate().font_weight(FontWeight::SEMIBOLD).child(c.latest.title.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(color(palette::MUTED))
                        .children(c.latest.subtitle.clone()),
                )
                .when(c.count > 1, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_full()
                            .bg(color(palette::MENTION_BADGE))
                            .text_size(px(11.5))
                            .text_color(gpui::white())
                            .child(c.count.to_string()),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(color(palette::MUTED_2))
                .line_clamp(2)
                .text_ellipsis()
                .child(c.latest.body.split_whitespace().collect::<Vec<_>>().join(" ")),
        )
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            open(Some(request.clone()), cx);
        })
}

#[cfg(target_os = "macos")]
mod platform {
    use gpui::{Bounds, Pixels};
    use objc2_app_kit::NSView;
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    /// Puts the alert with this NSView at `bounds` (from the top left of its screen) and shows it
    /// without taking the focus. Main thread only, like every GPUI task.
    pub fn show(ns_view: usize, bounds: Bounds<Pixels>) {
        // SAFETY: the view of a window that was open a moment ago on this (the main) thread.
        let view = unsafe { &*(ns_view as *const NSView) };
        let Some(window) = view.window() else { return };
        // A panel disappears by default when its app isn't in front, which is just when this one
        // is needed, also after ⌘W hid the app.
        window.setHidesOnDeactivate(false);
        window.setCanHide(false);
        if let Some(screen) = window.screen() {
            let screen = screen.frame();
            let (width, height) = (f64::from(bounds.size.width), f64::from(bounds.size.height));
            let left = screen.origin.x + f64::from(bounds.origin.x);
            // AppKit counts from the bottom.
            let bottom = screen.origin.y + screen.size.height - f64::from(bounds.origin.y) - height;
            window.setFrame_display(NSRect::new(NSPoint::new(left, bottom), NSSize::new(width, height)), true);
        }
        window.orderFrontRegardless();
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` attribute would come along.
    use super::{add, bounds_on, plural};
    use crate::notify::Decision;
    use crate::settings::AlertPlace;
    use gpui::{Bounds, point, px, size};

    fn message(channel: &str, post: &str) -> Decision {
        Decision { title: "bruno".into(), subtitle: None, body: post.into(), channel_id: channel.into(), post_id: post.into() }
    }

    #[test]
    fn messages_are_grouped_per_conversation() {
        let mut list = Vec::new();
        for (server, channel, post) in [("s", "a", "1"), ("s", "b", "2"), ("t", "a", "3"), ("s", "a", "4")] {
            add(&mut list, server, message(channel, post));
        }
        let seen: Vec<(&str, &str, usize)> = list.iter().map(|c| (c.server_id.as_str(), c.latest.post_id.as_str(), c.count)).collect();
        assert_eq!(seen, [("s", "4", 2), ("t", "3", 1), ("s", "2", 1)]);
    }

    #[test]
    fn stays_inside_the_usable_area() {
        let area = Bounds::new(point(px(0.), px(25.)), size(px(1440.), px(875.)));
        let at = |place| bounds_on(area, px(100.), place);
        assert_eq!(at(AlertPlace::TopRight), Bounds::new(point(px(1046.), px(39.)), size(px(380.), px(100.))));
        assert_eq!(at(AlertPlace::TopCenter).center().x, area.center().x);
        assert_eq!(at(AlertPlace::TopCenter).top(), px(39.));
        assert_eq!(at(AlertPlace::RightCenter).center().y, area.center().y);
        assert_eq!(at(AlertPlace::RightCenter).right(), px(1426.));
        let tiny = Bounds::new(point(px(0.), px(0.)), size(px(200.), px(80.)));
        assert_eq!(bounds_on(tiny, px(100.), AlertPlace::TopRight).size, size(px(172.), px(52.)));
    }

    #[test]
    fn counts_read_naturally() {
        assert_eq!(plural(1, "new message", "new messages"), "1 new message");
        assert_eq!(plural(3, "new message", "new messages"), "3 new messages");
    }
}
