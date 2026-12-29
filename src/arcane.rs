//! The Arcane theme's scene (DESIGN.md §4): a night where magic is written in code. A wizard's tower
//! with a terminal in its window stands under the moon of tonight, a summoning circle turns with
//! code for runes, and the stars draw constellations a programmer knows. Now and then a spell types
//! itself, a star falls, or a dragon passes that breathes binary. A click casts a small spell.
//!
//! It moves under the same rules as the sea (`sea.rs`), whose drawing helpers it uses: slowly
//! ([`CALM_FPS`], [`LIVELY_FPS`] while something happens), only in the active window, and frames
//! that only move the scene reuse the cached views (see `Shell::sync_scene`).
use crate::sea::{Opening, at, ellipse, filled, noise, paint, tint, trace};
use gpui::*;
use std::f32::consts::TAU;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const CALM_FPS: u64 = 12;
const LIVELY_FPS: u64 = 30;
/// Seconds before the first visitor, and the range between the next ones.
const FIRST_VISIT: f32 = 6.;
const VISIT_EVERY: std::ops::Range<f32> = 25. ..60.;
/// Clicked spells in the air at once.
const MAX_BURSTS: usize = 8;
const BURST: f32 = 1.3;
/// A constellation is drawn, stays, and fades within this many seconds.
const CONSTELLATION: f32 = 24.;
/// Characters per second at which a spell is typed.
const TYPING: f32 = 15.;

/// The sky from the top to the horizon.
pub const NIGHT: [u32; 3] = [0x0a0719, 0x24164d, 0x5a3285];
/// The ground from the horizon to the bottom of the window.
pub const GROUND: [u32; 2] = [0x1a1236, 0x0d0a1a];
const HILLS: [u32; 3] = [0x3a2468, 0x281a4c, 0x1a1236];
const TOWER: u32 = 0x120c26;
const TOWER_LIT: u32 = 0x221840;
const STAR: u32 = 0xf3ecff;
const MOON: u32 = 0xf6efd8;
const VIOLET: u32 = 0xb592ff;
const MINT: u32 = 0x6ff0d0;
const GOLD: u32 = 0xffd37a;
const DRAGON: u32 = 0x0e0920;

// Shapes in the notation of `sea::trace`. The tower stands on (0, 0); the dragon faces right.
const KEEP: &str = "M-14 6L-10-56L-15-61L-15-70L15-70L15-61L10-56L14 6Z";
/// Its roof is a wizard's hat, bent at the tip.
const HAT: &str = "M-21-69Q-8-84-4-104Q0-113 11-110Q5-107 6-100Q8-84 21-69Z";
const TURRET: &str = "M9-30L16-37L16-51L30-51L30-37L24-31L11-20Z";
const TURRET_ROOF: &str = "M13-50Q21-58 23-73Q25-58 33-50Z";
/// The side of the tower that the moon shines on.
const KEEP_LIT: &str = "M-14 6L-10-56L-15-61L-15-70L-9-70L-9-61L-5-56L-7 6Z";
const DRAGON_BODY: &str = "M60-8Q55-14 46-14L38-21L41-13Q34-12 30-6C20-10 4-10-10-5C-26 1-40 2-56-7L-70-15L-65-5L-73 1L-57-2C-44 9-26 10-10 8C6 11 22 9 32 1Q40 0 45-4L60-5Z";
const DRAGON_WING: &str = "M16-6C14-24 4-40-16-50C-12-41-14-35-18-30C-22-33-28-33-34-30C-28-26-26-21-26-16C-20-15-12-10-8-4Z";

/// Stars joined by lines. One unit is half its height; y down.
struct Constellation {
    stars: &'static [(f32, f32)],
    lines: &'static [(usize, usize)],
}

const CONSTELLATIONS: [Constellation; 5] = [
    // {  }
    Constellation {
        stars: &[(-0.6, -1.), (-0.95, -0.8), (-0.95, -0.25), (-1.3, 0.), (-0.95, 0.25), (-0.95, 0.8), (-0.6, 1.), (0.6, -1.), (0.95, -0.8), (0.95, -0.25), (1.3, 0.), (0.95, 0.25), (0.95, 0.8), (0.6, 1.)],
        lines: &[(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (7, 8), (8, 9), (9, 10), (10, 11), (11, 12), (12, 13)],
    },
    // λ
    Constellation {
        stars: &[(-0.6, -1.), (-0.25, -0.85), (0., -0.2), (0.35, 0.6), (0.75, 1.), (-0.35, 0.45), (-0.7, 1.)],
        lines: &[(0, 1), (1, 2), (2, 3), (3, 4), (2, 5), (5, 6)],
    },
    // </>
    Constellation {
        stars: &[(-0.95, -0.65), (-1.6, 0.), (-0.95, 0.65), (0.35, -1.), (0., 0.), (-0.35, 1.), (0.95, -0.65), (1.6, 0.), (0.95, 0.65)],
        lines: &[(0, 1), (1, 2), (3, 4), (4, 5), (6, 7), (7, 8)],
    },
    // A branch that is merged again.
    Constellation {
        stars: &[(-0.5, 1.), (-0.5, 0.55), (-0.5, 0.), (-0.5, -0.55), (-0.5, -1.), (0.45, 0.2), (0.45, -0.25)],
        lines: &[(0, 1), (1, 2), (2, 3), (3, 4), (1, 5), (5, 6), (6, 3)],
    },
    // A wand with its spark.
    Constellation {
        stars: &[(-1.1, 1.), (-0.4, 0.4), (0.3, -0.2), (0.45, -0.95), (0.95, -0.75), (1.1, -0.1), (0.75, 0.3)],
        lines: &[(0, 1), (1, 2), (2, 3), (2, 4), (2, 5), (2, 6)],
    },
];

/// The runes on the rim of the circle, and what rises from it.
const RUNES: [&str; 18] = ["{", "λ", "=>", "0", "fn", ";", "&&", "1", "∴", "}", "::", "?", "</>", "*", "[]", "||", "#", "Ω"];

const SPELLS: &[&str] = &[
    "sudo lumos",
    "cast!(fireball);",
    "while !coffee.is_empty() { brew(); }",
    "git commit -m \"works by magic\"",
    "SELECT * FROM grimoire;",
    "fn wand() -> Result<Spell, Frog>",
    "let there = Light::new();",
    "unsafe { summon(demon) }",
    "rm -rf /dev/curses",
    "if (moon.isFull()) deploy();",
    "chmod +x broomstick",
    "abra.kadabra().await?",
    "bin/magento spell:cast --all",
    "familiar.fetch(\"origin/owl\")",
    "// here be dragons",
    "impl Drop for Potion {}",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Types itself above the circle, and dissolves.
    Spell(&'static str),
    Comet,
    Dragon,
}

#[derive(Clone, Copy, Debug)]
struct Visitor {
    kind: Kind,
    /// Scene time at which it appears and how long it stays.
    start: f32,
    lasts: f32,
    /// 1 to the right, -1 to the left.
    dir: f32,
    /// 0..1 across the opening.
    at: f32,
}

/// A clicked spell, in window coordinates.
#[derive(Clone, Copy, Debug)]
struct Burst {
    start: f32,
    x: f32,
    y: f32,
    rune: usize,
}

pub struct Arcane {
    opening: Opening,
    /// Seconds the scene has moved; stands still while paused, so it continues where it was.
    time: f32,
    last: Instant,
    visitors: Vec<Visitor>,
    next_visit: f32,
    visits: usize,
    spells: usize,
    bursts: Vec<Burst>,
    seed: u32,
    ticked: bool,
    ticker: Option<Task<()>>,
}

impl Arcane {
    pub fn new(_: &mut Context<Self>) -> Self {
        Self::quiet()
    }

    fn quiet() -> Self {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos()) | 1;
        Self { opening: Opening::default(), time: 0., last: Instant::now(), visitors: Vec::new(), next_visit: FIRST_VISIT, visits: 0, spells: seed as usize % SPELLS.len(), bursts: Vec::new(), seed, ticked: false, ticker: None }
    }

    /// Called by the shell on every render, just before the scene itself renders.
    pub fn sync(&mut self, opening: Opening, moving: bool, cx: &mut Context<Self>) {
        self.opening = opening;
        if moving == self.ticker.is_some() {
            return;
        }
        self.last = Instant::now();
        self.ticker = moving.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    let Ok(fps) = this.update(cx, |this, _| this.fps()) else { break };
                    cx.background_executor().timer(Duration::from_micros(1_000_000 / fps)).await;
                    if this.update(cx, |this, cx| this.step(cx)).is_err() {
                        break;
                    }
                }
            })
        });
    }

    /// A click casts a spell there (not while the scene stands still).
    pub fn click(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        if self.ticker.is_some() && self.cast(to.x.into(), to.y.into()) {
            // Not only at the next slow frame: the next render starts a new ticker.
            self.ticker = None;
            cx.notify();
        }
    }

    fn cast(&mut self, x: f32, y: f32) -> bool {
        let o = self.opening;
        if !(o.left..=o.right).contains(&x) || !(o.top..=o.bottom).contains(&y) || self.bursts.len() >= MAX_BURSTS {
            return false;
        }
        let rune = (self.random() * RUNES.len() as f32) as usize % RUNES.len();
        self.bursts.push(Burst { start: self.time, x, y, rune });
        true
    }

    /// Whether the scene moved since the last call: the reason for this frame, or one of them.
    pub fn take_tick(&mut self) -> bool {
        std::mem::take(&mut self.ticked)
    }

    fn fps(&self) -> u64 {
        if self.visitors.is_empty() && self.bursts.is_empty() { CALM_FPS } else { LIVELY_FPS }
    }

    fn step(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        // After a stall (sleep, a long frame) the scene goes on without a jump.
        self.advance((now - self.last).as_secs_f32().min(0.2));
        self.last = now;
        self.ticked = true;
        cx.notify();
    }

    fn advance(&mut self, dt: f32) {
        self.time += dt;
        let t = self.time;
        self.visitors.retain(|v| t < v.start + v.lasts);
        self.bursts.retain(|b| t < b.start + BURST);
        if t >= self.next_visit {
            self.invite();
            self.next_visit = t + fixed_pause().unwrap_or_else(|| VISIT_EVERY.start + (VISIT_EVERY.end - VISIT_EVERY.start) * self.random());
        }
    }

    fn invite(&mut self) {
        // Mostly spells; the dragon stays special.
        let kind = match self.visits % 6 {
            1 | 4 => Kind::Comet,
            3 => Kind::Dragon,
            _ => {
                self.spells += 1;
                Kind::Spell(SPELLS[self.spells * 7 % SPELLS.len()])
            }
        };
        self.visits += 1;
        let lasts = match kind {
            Kind::Spell(text) => spell_times(text).2,
            Kind::Comet => 1.5,
            Kind::Dragon => 20.,
        };
        let dir = if self.random() < 0.5 { 1. } else { -1. };
        let at = 0.25 + 0.5 * self.random();
        self.visitors.push(Visitor { kind, start: self.time, lasts, dir, at });
    }

    /// 0..1, xorshift: good enough to choose a place in the sky.
    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// `RUSTYMATTER_ARCANE_VISITS=<seconds>` fixes the time between visitors, to test them.
fn fixed_pause() -> Option<f32> {
    static FIXED: OnceLock<Option<f32>> = OnceLock::new();
    *FIXED.get_or_init(|| std::env::var("RUSTYMATTER_ARCANE_VISITS").ok()?.parse().ok())
}

/// When a spell has been typed, when it starts to dissolve, and when it is gone.
fn spell_times(text: &str) -> (f32, f32, f32) {
    let typed = text.chars().count() as f32 / TYPING;
    (typed, typed + 2.6, typed + 4.4)
}

/// The phase of the moon at a Unix time: 0 new, 0.25 first quarter, 0.5 full, 0.75 last quarter.
fn moon_phase(unix: i64) -> f32 {
    // From the new moon of 2000-01-06 18:14 UTC, in mean months: right to within a day.
    const NEW_MOON: i64 = 947_182_440;
    const MONTH: f64 = 29.530_588 * 86_400.;
    ((unix - NEW_MOON) as f64 / MONTH).rem_euclid(1.) as f32
}

fn ease(v: f32) -> f32 {
    let v = v.clamp(0., 1.);
    v * v * (3. - 2. * v)
}

impl Render for Arcane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (opening, time, visitors, bursts) = (self.opening, self.time, self.visitors.clone(), self.bursts.clone());
        canvas(|_, _, _| {}, move |bounds, _, window, cx| Scene::new(bounds, opening, time).paint(&visitors, &bursts, window, cx)).absolute().inset_0()
    }
}

/// One frame of the scene.
struct Scene {
    w: f32,
    h: f32,
    opening: Opening,
    horizon: f32,
    /// Height of the open sky.
    sky: f32,
    t: f32,
}

impl Scene {
    fn new(bounds: Bounds<Pixels>, opening: Opening, t: f32) -> Self {
        let sky = (opening.bottom - opening.top) * 0.74;
        Self { w: bounds.size.width.into(), h: bounds.size.height.into(), opening, horizon: opening.top + sky, sky, t }
    }

    fn across(&self, u: f32) -> f32 {
        self.opening.left + (self.opening.right - self.opening.left) * u
    }

    /// Upper edge of a row of hills at `x`; 0 is the farthest.
    fn hill(&self, row: usize, x: f32) -> f32 {
        let (i, x) = (row as f32, x - self.opening.left);
        let high = self.sky * (0.13 - 0.035 * i);
        let long = 420. - 70. * i;
        self.horizon + self.sky * 0.05 * i - high * (0.55 + 0.45 * (x / long * TAU + i * 2.4).sin() + 0.18 * (x / long * 2.7 * TAU + i).sin())
    }

    /// Middle and radii of the summoning circle, which lies on the ground.
    fn circle(&self) -> (f32, f32, f32, f32) {
        let ry = ((self.opening.bottom - self.horizon) * 0.36).max(7.);
        let rx = (ry * 5.).min((self.opening.right - self.opening.left) * 0.3);
        (self.across(0.46), self.opening.bottom - ry * 1.28, rx, ry)
    }

    /// How much magic is in the air: 0 at rest, 1 while a spell is cast.
    fn charge(&self, visitors: &[Visitor]) -> f32 {
        visitors
            .iter()
            .filter(|v| matches!(v.kind, Kind::Spell(_)))
            .map(|v| {
                let age = self.t - v.start;
                ease(age / 1.2).min(ease((v.lasts - age) / 1.5))
            })
            .fold(0., f32::max)
    }

    fn paint(&self, visitors: &[Visitor], bursts: &[Burst], window: &mut Window, cx: &mut App) {
        if self.w < 1. || self.h <= self.horizon {
            return;
        }
        self.paint_sky(window);
        self.paint_moon(moon_phase(jiff::Timestamp::now().as_second()), window);
        self.paint_constellation(window);
        for v in visitors.iter().filter(|v| v.kind == Kind::Comet) {
            self.paint_comet(v, window);
        }
        self.paint_hills(0, window);
        for v in visitors.iter().filter(|v| v.kind == Kind::Dragon) {
            self.paint_dragon(v, window, cx);
        }
        self.paint_hills(1, window);
        self.paint_tower(window);
        self.paint_hills(2, window);
        let charge = self.charge(visitors);
        self.paint_circle(charge, window, cx);
        self.paint_motes(charge, window, cx);
        for v in visitors {
            if let Kind::Spell(text) = v.kind {
                self.paint_spell(text, self.t - v.start, window, cx);
            }
        }
        for burst in bursts {
            self.paint_burst(burst, window, cx);
        }
    }

    fn paint_sky(&self, window: &mut Window) {
        let middle = self.opening.top + self.sky * 0.45;
        for (from, to, colors) in [(0., middle, [NIGHT[0], NIGHT[1]]), (middle, self.horizon + 2., [NIGHT[1], NIGHT[2]])] {
            let part = Bounds::new(at(0., from), size(px(self.w), px(to - from + 0.5)));
            window.paint_quad(fill(part, linear_gradient(180., linear_color_stop(rgb(colors[0]), 0.), linear_color_stop(rgb(colors[1]), 1.))));
        }
        for i in 0..110 {
            let i = i as f32;
            let (x, up) = (noise(i + 3.) * self.w, noise(i + 140.));
            // Fewer and fainter stars near the horizon.
            let y = self.horizon * up * up.sqrt();
            let twinkle = 0.65 + 0.35 * (self.t * (0.5 + 1.4 * noise(i + 60.)) + i).sin();
            let r = 0.6 + 0.9 * noise(i + 220.).powi(3);
            let star = Bounds::new(at(x - r, y - r), size(px(2. * r), px(2. * r)));
            let color = if i % 9. == 0. { GOLD } else if i % 7. == 0. { VIOLET } else { STAR };
            window.paint_quad(fill(star, tint(color, twinkle * (0.95 - 0.6 * up))).corner_radii(px(r)));
        }
    }

    fn paint_moon(&self, phase: f32, window: &mut Window) {
        let r = (self.sky * 0.13).clamp(7., 23.);
        let (x, y) = (self.across(0.13), self.opening.top + self.sky * 0.34);
        let disc = Bounds::new(at(x - r, y - r), size(px(2. * r), px(2. * r)));
        let full = 0.5 - 0.5 * (phase * TAU).cos();
        let halo = |blur: f32, alpha: f32| BoxShadow { color: tint(MOON, alpha), offset: point(px(0.), px(0.)), blur_radius: px(blur), spread_radius: px(r * 0.2), inset: false };
        window.paint_drop_shadows(disc, px(r).into(), &[halo(r * 2.2, 0.05 + 0.2 * full), halo(r * 0.8, 0.05 + 0.15 * full)]);
        window.paint_quad(fill(disc, rgb(0x33265c)).corner_radii(px(r)));
        // The lit side, up to the line between day and night there: a half ellipse.
        let k = 0.5523;
        let side = if phase < 0.5 { 1. } else { -1. };
        let line = side * r * (phase * TAU).cos();
        let mut lit = filled();
        lit.move_to(at(x, y - r));
        lit.cubic_bezier_to(at(x + side * r, y), at(x + side * r * k, y - r), at(x + side * r, y - r * k));
        lit.cubic_bezier_to(at(x, y + r), at(x + side * r, y + r * k), at(x + side * r * k, y + r));
        lit.cubic_bezier_to(at(x + line, y), at(x + line * k, y + r), at(x + line, y + r * k));
        lit.cubic_bezier_to(at(x, y - r), at(x + line, y - r * k), at(x + line * k, y - r));
        lit.close();
        paint(lit, rgb(MOON), window);
    }

    fn paint_constellation(&self, window: &mut Window) {
        // No room between the moon and the tower in a low window.
        if self.sky < 70. {
            return;
        }
        let turn = (self.t / CONSTELLATION).floor();
        let age = self.t - turn * CONSTELLATION;
        let shape = &CONSTELLATIONS[turn as usize % CONSTELLATIONS.len()];
        let seen = ease(age / 1.5).min(ease((CONSTELLATION - 1. - age) / 3.));
        let k = self.sky * 0.2;
        let (cx, cy) = (self.across(0.34 + 0.24 * noise(turn + 8.)), self.opening.top + self.sky * 0.33);
        let place = |i: usize| (cx + shape.stars[i].0 * k, cy + shape.stars[i].1 * k);
        // One line after another.
        let drawn = (age - 1.) / 5. * shape.lines.len() as f32;
        let mut lines = PathBuilder::stroke(px(1.1));
        let mut any = false;
        for (n, (a, b)) in shape.lines.iter().enumerate() {
            let part = (drawn - n as f32).clamp(0., 1.);
            if part > 0. {
                let (a, b) = (place(*a), place(*b));
                lines.move_to(at(a.0, a.1));
                lines.line_to(at(a.0 + (b.0 - a.0) * part, a.1 + (b.1 - a.1) * part));
                any = true;
            }
        }
        if any {
            paint(lines, tint(VIOLET, 0.6 * seen), window);
        }
        let mut stars = filled();
        let mut glow = filled();
        for i in 0..shape.stars.len() {
            let (x, y) = place(i);
            let r = 1.7 + 0.4 * (self.t * 1.3 + i as f32 * 1.7).sin();
            ellipse(&mut glow, x, y, r * 2.6, r * 2.6);
            ellipse(&mut stars, x, y, r, r);
        }
        paint(glow, tint(VIOLET, 0.22 * seen), window);
        paint(stars, tint(STAR, seen), window);
    }

    fn paint_comet(&self, v: &Visitor, window: &mut Window) {
        let u = (self.t - v.start) / v.lasts;
        if !(0. ..=1.).contains(&u) {
            return;
        }
        let long = self.sky * 1.5;
        let head = (self.across(v.at) + v.dir * long * (u - 0.4), self.opening.top + self.sky * (0.05 + 0.5 * u));
        let seen = (u * 6.).min((1. - u) * 3.).min(1.);
        // Against the direction it moves in.
        let (dx, dy) = (-v.dir * long, -self.sky * 0.5);
        let len = dx.hypot(dy);
        let (dx, dy) = (dx / len, dy / len);
        for (tail, half, alpha) in [(self.sky * 0.6, 1.1, 0.35), (self.sky * 0.3, 1.5, 0.8)] {
            let mut path = filled();
            path.move_to(at(head.0 - dy * half, head.1 + dx * half));
            path.line_to(at(head.0 + dx * tail, head.1 + dy * tail));
            path.line_to(at(head.0 + dy * half, head.1 - dx * half));
            path.close();
            paint(path, tint(STAR, alpha * seen), window);
        }
        let mut core = filled();
        ellipse(&mut core, head.0, head.1, 2.2, 2.2);
        paint(core, tint(STAR, seen), window);
        for i in 0..9 {
            let i = i as f32;
            let back = self.sky * (0.08 + 0.55 * noise(i + 31.));
            let spark = Bounds::new(at(head.0 + dx * back + (noise(i) - 0.5) * 9., head.1 + dy * back + (noise(i + 5.) - 0.3) * 10.), size(px(1.6), px(1.6)));
            window.paint_quad(fill(spark, tint(GOLD, seen * (0.4 + 0.6 * (self.t * 17. + i).sin().abs()))).corner_radii(px(0.8)));
        }
    }

    fn paint_hills(&self, row: usize, window: &mut Window) {
        let step = 18f32.max(self.w / 120.);
        let mut hills = filled();
        hills.move_to(at(0., self.h));
        for i in 0..=(self.w / step).ceil() as usize {
            let x = i as f32 * step;
            hills.line_to(at(x, self.hill(row, x)));
        }
        hills.line_to(at(self.w + step, self.h));
        hills.close();
        if row < 2 {
            paint(hills, rgb(HILLS[row]), window);
        } else {
            // The nearest ones are the ground of the rest of the window.
            paint(hills, linear_gradient(180., linear_color_stop(rgb(GROUND[0]), 0.), linear_color_stop(rgb(GROUND[1]), 1.)), window);
        }
    }

    fn paint_tower(&self, window: &mut Window) {
        let k = (self.sky / 150.).clamp(0.3, 1.2);
        let x = self.across(0.83);
        let y = self.hill(1, x) + 4. * k;
        let place = |px: f32, py: f32| at(x + k * px, y + k * py);
        for shape in [TURRET, TURRET_ROOF, KEEP, HAT] {
            paint(trace(shape, place), rgb(TOWER), window);
        }
        paint(trace(KEEP_LIT, place), rgb(TOWER_LIT), window);
        // The band and the buckle of the hat.
        paint(trace("M-18-72Q0-68 18-72L16-76Q0-72-16-76Z", place), rgb(0x6d4bb8), window);
        paint(trace("M-3-75L3-75L3-70L-3-70Z", place), rgb(GOLD), window);
        // Someone is still at work: a terminal glows in the window, and flickers now and then.
        let glow = 0.85 + 0.1 * (self.t * 2.1).sin() + 0.05 * (self.t * 7.3).sin();
        let mut light = filled();
        for r in [17., 12., 8.] {
            let c = place(0., -38.);
            ellipse(&mut light, c.x.into(), c.y.into(), r * k, r * 1.15 * k);
            paint(std::mem::replace(&mut light, filled()), tint(MINT, 0.07 * glow), window);
        }
        paint(trace("M-5.5-31L-5.5-41Q-5.5-47 0-47Q5.5-47 5.5-41L5.5-31Z", place), tint(0x17463f, 1.), window);
        let mut prompt = PathBuilder::stroke(px((1.3 * k).max(0.8)));
        prompt.move_to(place(-3.4, -40.5));
        prompt.line_to(place(-1., -38.4));
        prompt.line_to(place(-3.4, -36.3));
        paint(prompt, tint(MINT, glow), window);
        if self.t.fract() < 0.55 {
            let cursor = place(0.6, -37.3);
            window.paint_quad(fill(Bounds::new(cursor, size(px(3.2 * k), px((1.4 * k).max(1.)))), tint(MINT, glow)));
        }
        let candle = 0.8 + 0.2 * (self.t * 3.7).sin() * (self.t * 1.3).sin();
        for (cx, cy, w, h) in [(23., -45.5, 3.4, 5.), (0., -17., 3., 4.6), (1., -64., 2.6, 3.6)] {
            let c = place(cx - w / 2., cy);
            window.paint_quad(fill(Bounds::new(c, size(px(w * k), px(h * k))), tint(GOLD, candle)).corner_radii(px(k)));
        }
    }

    /// A character of code, with its middle at (`x`, `y`).
    #[allow(clippy::too_many_arguments)]
    fn glyph(&self, text: &'static str, x: f32, y: f32, high: f32, color: Hsla, window: &mut Window, cx: &mut App) {
        if color.a < 0.02 || high < 4. {
            return;
        }
        let line = window.text_system().shape_line(text.into(), px(high), &[run(text.len(), color)], None);
        let origin = point(px(x) - line.width() / 2., px(y - high * 0.62));
        line.paint(origin, px(high * 1.24), TextAlign::Left, None, window, cx).ok();
    }

    fn paint_circle(&self, charge: f32, window: &mut Window, cx: &mut App) {
        let (cx0, cy, rx, ry) = self.circle();
        let breath = 0.5 + 0.5 * (self.t * 0.8).sin();
        let power = 0.55 + 0.12 * breath + 0.33 * charge;
        // Many faint layers, so no edge shows.
        for i in 0..12 {
            let r = 0.5 + 0.1 * i as f32;
            let mut glow = filled();
            ellipse(&mut glow, cx0, cy, rx * r, ry * r);
            paint(glow, tint(VIOLET, (0.013 + 0.018 * charge) * (0.8 + 0.4 * breath)), window);
        }
        for (r, thick) in [(1., 1.6), (0.93, 0.8), (0.68, 1.1)] {
            let mut ring = PathBuilder::stroke(px(thick));
            ellipse(&mut ring, cx0, cy, rx * r, ry * r);
            paint(ring, tint(VIOLET, power), window);
        }
        let on = |angle: f32, r: f32| at(cx0 + rx * r * angle.cos(), cy + ry * r * angle.sin());
        // A star of seven points, turning against the runes.
        let turn = -self.t * (0.1 + 0.05 * charge);
        let mut star = PathBuilder::stroke(px(1.));
        for i in 0..7 {
            star.move_to(on(turn + i as f32 * TAU / 7., 0.68));
            star.line_to(on(turn + (i + 3) as f32 * TAU / 7., 0.68));
        }
        paint(star, tint(MINT, power * 0.75), window);
        let n = if rx < 60. { 9 } else { RUNES.len() };
        for (i, rune) in RUNES.iter().take(n).enumerate() {
            let angle = self.t * 0.07 + i as f32 * TAU / n as f32;
            let p = on(angle, 0.81);
            // Those in front are nearer.
            let near = 0.5 + 0.5 * angle.sin();
            self.glyph(rune, p.x.into(), p.y.into(), (ry * 0.36).clamp(5., 12.) * (0.8 + 0.35 * near), tint(GOLD, power * (0.6 + 0.4 * near)), window, cx);
        }
    }

    /// Bits of code that rise from the circle and fade.
    fn paint_motes(&self, charge: f32, window: &mut Window, cx: &mut App) {
        let (cx0, cy, rx, _) = self.circle();
        for i in 0..14 {
            let i = i as f32;
            let turn = self.t / (7. + 5. * noise(i)) + noise(i + 17.);
            let (k, q) = (turn.floor(), turn.fract());
            let x = cx0 + (noise(k * 3. + i) - 0.5) * 1.7 * rx + 7. * (self.t * 0.6 + i).sin();
            let y = cy - q * self.sky * (0.4 + 0.25 * noise(i + 9.));
            let rune = RUNES[(noise(k * 7. + i * 5.) * RUNES.len() as f32) as usize % RUNES.len()];
            let color = if i % 3. == 0. { GOLD } else if i % 3. == 1. { MINT } else { VIOLET };
            self.glyph(rune, x, y, 8. + 4. * noise(i + 2.), tint(color, (q * TAU / 2.).sin() * (0.45 + 0.35 * charge)), window, cx);
        }
    }

    fn paint_spell(&self, text: &'static str, age: f32, window: &mut Window, cx: &mut App) {
        let (typed, fades, gone) = spell_times(text);
        let n = text.chars().count();
        let room = (self.opening.right - self.opening.left) * 0.8;
        let high = (self.sky * 0.1).clamp(10., 18.).min(room / n as f32 / 0.61);
        let step = f32::from(window.text_system().shape_line("0".into(), px(high), &[run(1, gpui::white())], None).width());
        let (left, y) = (self.circle().0 - step * n as f32 / 2., self.horizon - self.sky * 0.2);
        let shown = ((age * TYPING) as usize).min(n);
        let out = ((age - fades) / (gone - fades)).clamp(0., 1.);
        if out == 0. {
            // A dark haze, so the letters stand out from the stars.
            let haze = Bounds::new(at(left - 10., y - high * 0.85), size(px(step * n as f32 + 24.), px(high * 1.7)));
            window.paint_quad(fill(haze, tint(NIGHT[0], 0.65 * ease(age * 3.))).corner_radii(px(high * 0.4)));
        }
        for (i, (from, c)) in text.char_indices().take(shown).enumerate() {
            let i = i as f32;
            // Each letter flies up on its own.
            let q = (out * 1.5 - 0.5 * noise(i + 2.)).clamp(0., 1.);
            let (dx, dy) = ((noise(i + 71.) - 0.5) * 70. * q, -(26. + 34. * noise(i + 13.)) * q * q);
            // A letter is hot when it has just been written.
            let hot = 1. - ((age - i / TYPING) / 0.5).clamp(0., 1.);
            let color = if hot > 0. { crate::sea::mix(MINT, GOLD, hot).into() } else { tint(MINT, 1. - q) };
            self.glyph(&text[from..from + c.len_utf8()], left + step * (i + 0.5) + dx, y + dy, high, color, window, cx);
        }
        if out == 0. && (age < typed || age.fract() < 0.55) {
            let cursor = Bounds::new(at(left + step * shown as f32 + 1., y - high * 0.55), size(px(step * 0.85), px(high * 1.1)));
            window.paint_quad(fill(cursor, tint(GOLD, 0.9)));
        }
    }

    /// Flies past behind the tower, and breathes ones and zeros in the middle of the sky.
    fn paint_dragon(&self, v: &Visitor, window: &mut Window, cx: &mut App) {
        let u = (self.t - v.start) / v.lasts;
        if !(0. ..=1.).contains(&u) {
            return;
        }
        let k = (self.sky / 170.).clamp(0.3, 1.1);
        let along = if v.dir > 0. { u } else { 1. - u };
        let x = self.opening.left - 90. + (self.opening.right - self.opening.left + 180.) * along;
        let beat = self.t * 3.4;
        // The body sinks when the wings go up.
        let y = self.opening.top + self.sky * (0.5 - 0.1 * (u * TAU).sin()) + beat.cos() * 3.5 * k;
        let (sin, cos) = (-0.06 + 0.05 * (beat * 0.5).sin()).sin_cos();
        let place = |px: f32, py: f32| at(x + v.dir * k * (px * cos - py * sin), y + k * (px * sin + py * cos));
        // From above the back to below the belly.
        let flap = 0.25 + 0.85 * beat.sin();
        let wing = |shift: f32, lag: f32| move |px: f32, py: f32| (px + shift - 6. * (1. - (flap - lag).abs()).max(0.), -5. + (py + 5.) * (flap - lag));
        // One behind the other, so they are never both seen edge-on.
        let (near, far) = (wing(0., 0.), wing(9., 0.38));
        paint(trace(DRAGON_WING, |px, py| { let p = far(px, py); place(p.0, p.1) }), rgb(0x1b1238), window);
        paint(trace(DRAGON_BODY, place), rgb(DRAGON), window);
        paint(trace(DRAGON_WING, |px, py| { let p = near(px, py); place(p.0, p.1) }), rgb(DRAGON), window);
        let eye = place(47., -9.5);
        let mut dot = filled();
        ellipse(&mut dot, eye.x.into(), eye.y.into(), 1.5 * k.max(0.7), 1.5 * k.max(0.7));
        paint(dot, rgb(GOLD), window);
        let breath = ease((u - 0.34) / 0.05).min(ease((0.62 - u) / 0.05));
        if breath > 0. {
            for i in 0..26 {
                let i = i as f32;
                let turn = self.t * 1.1 + noise(i + 40.);
                let q = turn.fract();
                let bit = if noise(turn.floor() * 3. + i) < 0.5 { "0" } else { "1" };
                let mouth = place(62. + 78. * q, -5. + (noise(i + 4.) - 0.5) * 46. * q + 10. * q * q);
                let color = if q < 0.35 { STAR } else if q < 0.7 { GOLD } else { 0xff8a5c };
                self.glyph(bit, mouth.x.into(), mouth.y.into(), (6. + 6. * q) * k.max(0.8), tint(color, breath * (1. - q * q)), window, cx);
            }
        }
    }

    fn paint_burst(&self, burst: &Burst, window: &mut Window, cx: &mut App) {
        let q = (self.t - burst.start) / BURST;
        if !(0. ..1.).contains(&q) {
            return;
        }
        let out = 1. - (1. - q) * (1. - q);
        for (r, color) in [(38., VIOLET), (24., MINT)] {
            let mut ring = PathBuilder::stroke(px(1.4));
            ellipse(&mut ring, burst.x, burst.y, 4. + r * out, 4. + r * out);
            paint(ring, tint(color, 0.8 * (1. - q)), window);
        }
        for i in 0..16 {
            let i = i as f32;
            let angle = (i + noise(i + burst.start)) * TAU / 16.;
            let far = (26. + 40. * noise(i + 6. + burst.start)) * out;
            let r = 1.6 * (1. - q) + 0.4;
            let spark = Bounds::new(at(burst.x + far * angle.cos() - r, burst.y + far * angle.sin() + 26. * q * q - r), size(px(2. * r), px(2. * r)));
            window.paint_quad(fill(spark, tint(if i % 2. == 0. { GOLD } else { STAR }, 1. - q)).corner_radii(px(r)));
        }
        self.glyph(RUNES[burst.rune], burst.x, burst.y - 34. * out, 20., tint(GOLD, (1. - q) * 1.6), window, cx);
    }
}

fn run(len: usize, color: Hsla) -> TextRun {
    TextRun { len, font: Font { weight: FontWeight::BOLD, ..font(crate::theme::MONO_FAMILY) }, color, background_color: None, underline: None, strikethrough: None }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` macro would come along.
    use super::{Arcane, BURST, CONSTELLATIONS, DRAGON_BODY, DRAGON_WING, HAT, KEEP, KEEP_LIT, Kind, MAX_BURSTS, SPELLS, Scene, TURRET, TURRET_ROOF, moon_phase, spell_times};
    use crate::sea::{Opening, at, trace};
    use gpui::{Bounds, px, size};

    const OPENING: Opening = Opening { left: 330., right: 1440., top: 86., bottom: 338. };

    #[test]
    fn shapes_are_well_formed() {
        for shape in [KEEP, KEEP_LIT, HAT, TURRET, TURRET_ROOF, DRAGON_BODY, DRAGON_WING] {
            // `trace` asserts the number of coordinates per command.
            assert!(trace(shape, at).build().is_ok());
            assert!(shape.starts_with('M') && shape.ends_with('Z'));
        }
        for c in &CONSTELLATIONS {
            assert!(c.lines.iter().all(|(a, b)| a != b && *a < c.stars.len() && *b < c.stars.len()));
            // Every star is part of the figure.
            assert!((0..c.stars.len()).all(|i| c.lines.iter().any(|(a, b)| *a == i || *b == i)));
        }
    }

    #[test]
    fn visitors_come_and_go() {
        let mut scene = Arcane::quiet();
        scene.opening = OPENING;
        let (mut spells, mut dragons, mut comets) = (Vec::new(), 0, 0);
        while scene.time < 3600. {
            let before = scene.visits;
            scene.advance(0.1);
            if scene.visits > before {
                match scene.visitors.last().unwrap().kind {
                    Kind::Spell(text) => spells.push(text),
                    Kind::Dragon => dragons += 1,
                    Kind::Comet => comets += 1,
                }
            }
            assert!(scene.visitors.len() <= 2, "{:?}", scene.visitors);
        }
        // An hour: something every 25 to 60 seconds, mostly spells, and all of them get a turn.
        assert!((60..=145).contains(&scene.visits), "{}", scene.visits);
        assert!(spells.len() > comets && comets > dragons && dragons >= 9, "{} {comets} {dragons}", spells.len());
        spells.sort();
        spells.dedup();
        assert_eq!(spells.len(), SPELLS.len());
    }

    #[test]
    fn spells_are_typed_before_they_dissolve() {
        for text in SPELLS {
            let (typed, fades, gone) = spell_times(text);
            assert!(typed > 0. && typed < fades && fades < gone && gone < 8., "{text}");
            // One column per character in the monospace font.
            assert!(text.is_ascii());
        }
    }

    #[test]
    fn a_click_casts_a_spell() {
        let mut scene = Arcane::quiet();
        scene.opening = OPENING;
        scene.next_visit = f32::MAX;
        assert!(!scene.cast(100., 200.), "the sidebar");
        assert!(!scene.cast(700., 400.), "the messages");
        for _ in 0..MAX_BURSTS {
            assert!(scene.cast(700., 200.));
        }
        assert!(!scene.cast(700., 200.), "enough");
        (0..(BURST * 10.) as usize + 2).for_each(|_| scene.advance(0.1));
        assert!(scene.bursts.is_empty());
    }

    #[test]
    fn the_moon_is_the_one_outside() {
        // Total lunar eclipse of 2000-01-21 04:44 UTC, solar eclipse of 2024-04-08 18:17 UTC.
        assert!((moon_phase(948_429_840) - 0.5).abs() < 0.035);
        let new = moon_phase(1_712_600_220);
        assert!(!(0.035..=0.965).contains(&new), "{new}");
    }

    #[test]
    fn everything_fits_in_the_opening() {
        for (bottom, h) in [(338., 920.), (150., 480.)] {
            let o = Opening { bottom, ..OPENING };
            let scene = Scene::new(Bounds::new(at(0., 0.), size(px(1440.), px(h))), o, 0.);
            let (x, y, rx, ry) = scene.circle();
            assert!(x - rx > o.left && x + rx < o.right && y + ry <= o.bottom, "{y} {ry}");
            assert!(scene.horizon > o.top && scene.horizon < o.bottom);
            for i in 0..100 {
                assert!(scene.hill(0, o.left + i as f32 * 11.) > o.top + scene.sky * 0.6);
            }
        }
    }
}
