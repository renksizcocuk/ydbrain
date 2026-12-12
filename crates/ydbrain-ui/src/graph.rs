//! The vault graph (`.all-graph`): every vault as a lobe of a brain, notes as neurons, links as axons along
//! which signals travel and light the target neuron. The local graph shows one note's neighbourhood the same way.
//! Drag to move, wheel to zoom, hover for a note's name, click a neuron to open its note, double-click a lobe to
//! make its vault the current one. Everything is read from the vaults on disk; nothing leaves the machine.

use std::f64::consts::TAU;

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::CanvasRenderingContext2d as Ctx;
use ydbrain_ui_model::graph::{self, Graph, Sim};
use ydbrain_ui_model::paths;

use crate::engine;
use crate::store::{Store, View, use_store};

/// Hue step between vaults (the golden angle) and the first hue.
const HUE_STEP: f64 = 137.5;
const HUE_START: f64 = 200.0;
/// Depth of the local graph.
const LOCAL_DEPTH: usize = 2;
/// Most signals in flight.
const MAX_PULSES: usize = 220;
/// Default space between lobes.
const DEFAULT_GAP: f64 = 90.0;
/// Margins left around the brain when fitting it to the window.
const FIT_MARGIN_X: f64 = 80.0;
const FIT_MARGIN_Y: f64 = 130.0;
/// Zoom limits.
const MIN_ZOOM: f64 = 0.02;
const MAX_ZOOM: f64 = 10.0;
/// Pointer travel that turns a press into a drag, in pixels.
const DRAG_START: f64 = 3.0;
/// Squared pick distance for hovering a neuron, in pixels.
const PICK_RANGE2: f64 = 140.0;
/// Time spent on simulation per frame, in milliseconds.
const SIM_BUDGET_MS: f64 = 8.0;

/// One vault's lobe.
#[derive(Debug)]
struct Lobe {
    path: String,
    name: String,
    /// How many notes it holds, written in the interface language.
    count_label: String,
    current: bool,
    hue: f64,
    seed: f64,
    graph: Graph,
    sim: Sim,
    cx: f64,
    cy: f64,
}

/// A signal travelling along a link.
#[derive(Debug, Clone, Copy)]
struct Pulse {
    lobe: usize,
    edge: usize,
    forward: bool,
    start: f64,
    duration: f64,
    power: f64,
    depth: u32,
}

/// The camera: scale and offset.
#[derive(Debug, Clone, Copy)]
struct Camera {
    scale: f64,
    x: f64,
    y: f64,
}

/// A press on the canvas.
#[derive(Debug, Clone, Copy)]
struct Press {
    x: f64,
    y: f64,
    cam_x: f64,
    cam_y: f64,
    moved: bool,
}

/// Everything the drawing needs, kept outside the reactive graph (it changes every frame).
#[derive(Debug)]
struct Scene {
    lobes: Vec<Lobe>,
    pulses: Vec<Pulse>,
    cam: Camera,
    unit: f64,
    gap: f64,
    fitted: bool,
    moved_by_user: bool,
    fit_scale: f64,
    hover: Option<(usize, usize)>,
    clock: f64,
    ambient: f64,
    last_ms: f64,
    signals: bool,
    press: Option<Press>,
    width: f64,
    height: f64,
    dpr: f64,
    dark: bool,
    bg: String,
    fg: String,
    alive: bool,
}

fn random() -> f64 {
    web_sys::js_sys::Math::random()
}

fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

impl Scene {
    fn color(&self, lobe: &Lobe, light: f64, alpha: f64, shift: f64) -> String {
        format!(
            "hsla({:.1},{}%,{light:.1}%,{alpha:.3})",
            (lobe.hue + shift).rem_euclid(360.0),
            if self.dark { 26 } else { 60 }
        )
    }

    /// A neuron's world position with its slight sway.
    fn pos(&self, l: &Lobe, i: usize) -> (f64, f64) {
        let s = &l.sim;
        let a = self.clock * 0.6 + s.phase[i];
        let amp = 0.9 + 1.6 * s.z[i];
        (
            l.cx + s.px[i] + a.sin() * amp,
            l.cy + s.py[i] + (a * 0.83).cos() * amp,
        )
    }

    fn edge_at(&self, l: &Lobe, e: usize, t: f64) -> (f64, f64) {
        let (a, b) = (l.graph.edges[e * 2], l.graph.edges[e * 2 + 1]);
        let ((ax, ay), (bx, by)) = (self.pos(l, a), self.pos(l, b));
        let (dx, dy, c) = (bx - ax, by - ay, l.sim.curve[e]);
        let (mx, my) = ((ax + bx) / 2.0 - dy * c, (ay + by) / 2.0 + dx * c);
        let u = 1.0 - t;
        (
            u * u * ax + 2.0 * u * t * mx + t * t * bx,
            u * u * ay + 2.0 * u * t * my + t * t * by,
        )
    }

    /// A neuron fires: it glows and sends signals along its axons (or back along its dendrites at a dead end).
    fn fire(&mut self, li: usize, i: usize, power: f64, depth: Option<u32>) {
        let l = &mut self.lobes[li];
        l.sim.glow[i] = l.sim.glow[i].max(power);
        let Some(depth) = depth else { return };
        let mut picks: Vec<(usize, bool)> = l.sim.out[i].iter().map(|e| (*e, true)).collect();
        if picks.is_empty() {
            picks = l.sim.inn[i].iter().map(|e| (*e, false)).collect();
        }
        for k in (1..picks.len()).rev() {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss,
                reason = "a shuffle index"
            )]
            let j = (random() * (k + 1) as f64) as usize;
            picks.swap(k, j.min(k));
        }
        let count = picks.len().min(1 + usize::from(random() < 0.35));
        for (edge, forward) in picks.into_iter().take(count) {
            if self.pulses.len() >= MAX_PULSES {
                break;
            }
            self.pulses.push(Pulse {
                lobe: li,
                edge,
                forward,
                start: self.clock,
                duration: 0.9 + random() * 1.1,
                power,
                depth,
            });
        }
    }

    fn step(&mut self, dt: f64) {
        self.clock += dt;
        let total: usize = self.lobes.iter().map(|l| l.sim.n).sum();
        if self.signals && total > 0 {
            self.ambient -= dt;
            if self.ambient <= 0.0 {
                #[expect(clippy::cast_precision_loss, reason = "note counts are small")]
                let rate = 0.4 + total as f64 / 250.0;
                self.ambient = 1.4 / rate;
                let ready: Vec<usize> = (0..self.lobes.len())
                    .filter(|i| self.lobes[*i].sim.n > 0)
                    .collect();
                if !ready.is_empty() {
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        clippy::cast_precision_loss,
                        reason = "a random index"
                    )]
                    let li = ready[((random() * ready.len() as f64) as usize).min(ready.len() - 1)];
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        clippy::cast_precision_loss,
                        reason = "a random index"
                    )]
                    let i = ((random() * self.lobes[li].sim.n as f64) as usize)
                        .min(self.lobes[li].sim.n - 1);
                    self.fire(li, i, 0.55, Some(2));
                }
            }
        }
        let (done, keep): (Vec<Pulse>, Vec<Pulse>) = self
            .pulses
            .iter()
            .partition(|p| (self.clock - p.start) / p.duration >= 1.0);
        self.pulses = keep;
        for p in done {
            let g = &self.lobes[p.lobe].graph;
            let target = if p.forward {
                g.edges[p.edge * 2 + 1]
            } else {
                g.edges[p.edge * 2]
            };
            if p.depth > 0 && random() < 0.62 {
                self.fire(p.lobe, target, p.power * 0.85, Some(p.depth - 1));
            } else {
                let glow = &mut self.lobes[p.lobe].sim.glow[target];
                *glow = glow.max(p.power);
            }
        }
        let decay = (-dt * 2.2).exp();
        for l in &mut self.lobes {
            for g in &mut l.sim.glow {
                *g = if *g > 0.003 { *g * decay } else { 0.0 };
            }
        }
    }

    fn layout(&mut self) {
        let radii: Vec<f64> = self.lobes.iter().map(|l| l.sim.radius).collect();
        let (centres, unit) = graph::lobe_layout(&radii, self.gap);
        for (l, c) in self.lobes.iter_mut().zip(centres) {
            l.cx = c[0];
            l.cy = c[1];
        }
        self.unit = unit;
    }

    fn fit(&mut self) {
        let u = self.unit;
        let (minx, maxx, miny, maxy) = (-1.06 * u, 1.06 * u, -0.95 * u, 1.18 * u);
        let s = ((self.width - FIT_MARGIN_X) / (maxx - minx))
            .min((self.height - FIT_MARGIN_Y) / (maxy - miny));
        self.fit_scale = s.clamp(MIN_ZOOM, 3.0);
        self.cam.scale = self.fit_scale;
        self.cam.x = self.width / 2.0 - (minx + maxx) / 2.0 * self.cam.scale;
        self.cam.y = (self.height + 50.0) / 2.0 - (miny + maxy) / 2.0 * self.cam.scale;
    }

    fn pick(&self, px: f64, py: f64) -> Option<(usize, usize)> {
        let s = self.cam.scale;
        let mut best = None;
        let mut best_d = PICK_RANGE2;
        for (li, l) in self.lobes.iter().enumerate() {
            let (ox, oy) = (l.cx * s + self.cam.x, l.cy * s + self.cam.y);
            if (px - ox).hypot(py - oy) > l.sim.radius * s + 14.0 {
                continue;
            }
            for i in 0..l.sim.n {
                let (dx, dy) = (ox + l.sim.px[i] * s - px, oy + l.sim.py[i] * s - py);
                let d = dx * dx + dy * dy;
                if d < best_d {
                    best_d = d;
                    best = Some((li, i));
                }
            }
        }
        best
    }

    fn lobe_at(&self, px: f64, py: f64) -> Option<usize> {
        let s = self.cam.scale;
        self.lobes.iter().rposition(|l| {
            (px - (l.cx * s + self.cam.x)).hypot(py - (l.cy * s + self.cam.y))
                <= l.sim.radius * 1.4 * s
        })
    }
}

fn blob(ctx: &Ctx, ox: f64, oy: f64, r: f64, seed: f64) {
    const POINTS: u32 = 90;
    ctx.begin_path();
    for i in 0..=POINTS {
        let th = f64::from(i) / f64::from(POINTS) * TAU;
        let k = 1.1
            + 0.05 * (3.0 * th + seed).sin()
            + 0.04 * (7.0 * th + seed * 1.7).sin()
            + 0.03 * (13.0 * th + seed * 2.3).sin()
            + 0.015 * (23.0 * th + seed).sin();
        let (px, py) = (ox + th.cos() * r * k, oy + th.sin() * r * k * 1.12);
        if i == 0 {
            ctx.move_to(px, py);
        } else {
            ctx.line_to(px, py);
        }
    }
    ctx.close_path();
}

fn circle(ctx: &Ctx, x: f64, y: f64, r: f64) {
    ctx.begin_path();
    let _ = ctx.arc(x, y, r, 0.0, TAU);
}

fn radial(ctx: &Ctx, x: f64, y: f64, r0: f64, r1: f64, stops: &[(f32, String)]) {
    if let Ok(g) = ctx.create_radial_gradient(x, y, r0, x, y, r1) {
        for (at, c) in stops {
            let _ = g.add_color_stop(*at, c);
        }
        ctx.set_fill_style_canvas_gradient(&g);
    }
}

/// Small hue shift per project.
fn project_hue(gi: usize) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "project indexes are small")]
    let shifted = ((gi * 23) % 60) as f64;
    shifted - 30.0
}

fn off_screen(sc: &Scene, ox: f64, oy: f64, rs: f64) -> bool {
    ox + rs * 1.8 < 0.0
        || ox - rs * 1.8 > sc.width
        || oy + rs * 2.2 < -80.0
        || oy - rs * 1.5 > sc.height
}

#[expect(
    clippy::too_many_lines,
    reason = "one drawing pass in the layer order of the original view"
)]
fn draw(sc: &mut Scene, ctx: &Ctx) {
    let _ = ctx.set_transform(sc.dpr, 0.0, 0.0, sc.dpr, 0.0, 0.0);
    let _ = ctx.set_global_composite_operation("source-over");
    ctx.set_global_alpha(1.0);
    ctx.set_fill_style_str(&sc.bg);
    ctx.fill_rect(0.0, 0.0, sc.width, sc.height);
    let s = sc.cam.scale;
    let dark = sc.dark;
    let lit = |d: f64, l: f64| if dark { d } else { l };
    let highlighted: Option<std::collections::HashSet<usize>> = sc.hover.map(|(li, i)| {
        let l = &sc.lobes[li];
        let mut set = std::collections::HashSet::from([i]);
        for e in l.sim.out[i].iter().chain(&l.sim.inn[i]) {
            set.insert(l.graph.edges[e * 2]);
            set.insert(l.graph.edges[e * 2 + 1]);
        }
        set
    });
    let hot_in = |li: usize, i: usize| {
        sc.hover.is_some_and(|(hl, _)| hl == li)
            && highlighted.as_ref().is_some_and(|h| h.contains(&i))
    };
    let dimmed = |li: usize, i: usize, by: f64| {
        if sc.hover.is_some() && !hot_in(li, i) {
            by
        } else {
            1.0
        }
    };
    for li in 0..sc.lobes.len() {
        let l = &sc.lobes[li];
        let sim = &l.sim;
        let (ox, oy, rs) = (l.cx * s + sc.cam.x, l.cy * s + sc.cam.y, sim.radius * s);
        if off_screen(sc, ox, oy, rs) {
            continue;
        }
        radial(
            ctx,
            ox,
            oy,
            rs * 0.1,
            rs * 1.25,
            &[
                (0.0, sc.color(l, lit(55.0, 60.0), lit(0.16, 0.12), 0.0)),
                (1.0, sc.color(l, lit(55.0, 60.0), 0.0, 0.0)),
            ],
        );
        blob(ctx, ox, oy, rs, l.seed);
        ctx.fill();
        ctx.set_stroke_style_str(&sc.color(l, lit(66.0, 38.0), 0.35, 0.0));
        ctx.set_line_width(1.2);
        ctx.stroke();
        for gi in 0..sim.groups {
            if sim.gn[gi] < 2.0 {
                continue;
            }
            let (gx, gy) = (
                ox + sim.gx[gi] / sim.gn[gi] * s,
                oy + sim.gy[gi] / sim.gn[gi] * s * 1.2,
            );
            let gr = (sim.gn[gi].sqrt() * 11.0 + 18.0) * s;
            radial(
                ctx,
                gx,
                gy,
                0.0,
                gr,
                &[
                    (
                        0.0,
                        sc.color(l, lit(62.0, 55.0), lit(0.1, 0.08), project_hue(gi)),
                    ),
                    (1.0, sc.color(l, 60.0, 0.0, project_hue(gi))),
                ],
            );
            circle(ctx, gx, gy, gr);
            ctx.fill();
        }
        let edges = &l.graph.edges;
        let detail = s > 0.55 && edges.len() < 9000;
        let many = edges.len() >= 120_000;
        if !many {
            ctx.set_line_cap("round");
            for hot_pass in [false, true] {
                ctx.begin_path();
                for (k, pair) in edges.as_chunks::<2>().0.iter().enumerate() {
                    let (a, b) = (pair[0], pair[1]);
                    if (hot_in(li, a) && hot_in(li, b)) != hot_pass {
                        continue;
                    }
                    let ((pax, pay), (pbx, pby)) = (sc.pos(l, a), sc.pos(l, b));
                    let (ax, ay, bx, by) = (
                        ox + (pax - l.cx) * s,
                        oy + (pay - l.cy) * s,
                        ox + (pbx - l.cx) * s,
                        oy + (pby - l.cy) * s,
                    );
                    if (ax < -50.0 && bx < -50.0)
                        || (ax > sc.width + 50.0 && bx > sc.width + 50.0)
                        || (ay < -50.0 && by < -50.0)
                        || (ay > sc.height + 50.0 && by > sc.height + 50.0)
                    {
                        continue;
                    }
                    ctx.move_to(ax, ay);
                    if detail {
                        let (dx, dy, c) = (bx - ax, by - ay, sim.curve[k]);
                        ctx.quadratic_curve_to(
                            (ax + bx) / 2.0 - dy * c,
                            (ay + by) / 2.0 + dx * c,
                            bx,
                            by,
                        );
                    } else {
                        ctx.line_to(bx, by);
                    }
                }
                if hot_pass {
                    ctx.set_stroke_style_str(&sc.color(l, lit(78.0, 30.0), 0.95, 0.0));
                    ctx.set_line_width((0.8 + s * 0.7).max(1.3));
                } else {
                    ctx.set_stroke_style_str(&sc.color(l, lit(62.0, 40.0), lit(0.42, 0.5), 0.0));
                    ctx.set_line_width((0.5 + s * 0.5).clamp(0.5, 1.25));
                }
                ctx.stroke();
            }
            ctx.set_line_cap("butt");
        }
        if s > 0.7 && sim.n < 6000 {
            if sc.lobes[li].sim.dendrites.is_none() {
                let l = &sc.lobes[li];
                let made: Vec<Vec<graph::Segment>> = (0..l.sim.n)
                    .map(|i| {
                        let bias = l.sim.out[i].first().map_or(0.0, |e| {
                            let t = l.graph.edges[e * 2 + 1];
                            (l.sim.py[t] - l.sim.py[i]).atan2(l.sim.px[t] - l.sim.px[i])
                        });
                        graph::dendrites(i, l.graph.nodes[i].deg, bias, l.seed * 1000.0)
                    })
                    .collect();
                sc.lobes[li].sim.dendrites = Some(made);
            }
            let l = &sc.lobes[li];
            ctx.set_line_cap("round");
            for i in 0..l.sim.n {
                let (ppx, ppy) = sc.pos(l, i);
                let (nx, ny) = (ox + (ppx - l.cx) * s, oy + (ppy - l.cy) * s);
                if nx < -40.0 || nx > sc.width + 40.0 || ny < -40.0 || ny > sc.height + 40.0 {
                    continue;
                }
                let kz = 0.75 + l.sim.z[i] * 0.5;
                ctx.set_stroke_style_str(&sc.color(
                    l,
                    lit(66.0, 40.0),
                    lit(0.55, 0.6) * dimmed(li, i, 0.45) * (0.55 + l.sim.z[i] * 0.45),
                    project_hue(l.graph.nodes[i].gi),
                ));
                for seg in l
                    .sim
                    .dendrites
                    .as_ref()
                    .map_or(&[][..], |d| d[i].as_slice())
                {
                    ctx.set_line_width((seg[4] * 1.5 * s * kz * 0.55 + 0.25).max(0.4));
                    ctx.begin_path();
                    ctx.move_to(nx + seg[0] * s * kz, ny + seg[1] * s * kz);
                    ctx.line_to(nx + seg[2] * s * kz, ny + seg[3] * s * kz);
                    ctx.stroke();
                }
            }
            ctx.set_line_cap("butt");
        }
        let l = &sc.lobes[li];
        if s > 0.9 && !many && l.graph.edges.len() < 9000 {
            ctx.set_fill_style_str(&sc.color(l, lit(80.0, 30.0), 0.9, 0.0));
            for pair in l.graph.edges.as_chunks::<2>().0 {
                let tb = pair[1];
                let (tx, ty) = sc.pos(l, tb);
                let (sx, sy) = (ox + (tx - l.cx) * s, oy + (ty - l.cy) * s);
                if sx < -10.0 || sx > sc.width + 10.0 || sy < -10.0 || sy > sc.height + 10.0 {
                    continue;
                }
                let (fx, fy) = sc.pos(l, pair[0]);
                let (ex, ey) = (ox + (fx - l.cx) * s - sx, oy + (fy - l.cy) * s - sy);
                let d = ex.hypot(ey).max(1.0);
                #[expect(clippy::cast_precision_loss, reason = "link counts are small")]
                let deg = l.graph.nodes[tb].deg as f64;
                let r0 = (2.6 + deg.sqrt().min(4.0) * 0.8) * s * 0.9;
                circle(
                    ctx,
                    sx + ex / d * (r0 + 3.0 * s * 0.8),
                    sy + ey / d * (r0 + 3.0 * s * 0.8),
                    (1.5 * s * 0.8).max(1.0),
                );
                ctx.fill();
            }
        }
    }
    if dark {
        let _ = ctx.set_global_composite_operation("lighter");
    }
    if sc.signals {
        for p in &sc.pulses {
            let l = &sc.lobes[p.lobe];
            let t = ((sc.clock - p.start) / p.duration).min(1.0);
            let along = if p.forward { t } else { 1.0 - t };
            for trail in 0..5_u32 {
                let back = f64::from(trail) * 0.035;
                let t2 = (along - if p.forward { back } else { -back }).clamp(0.0, 1.0);
                let (wx, wy) = sc.edge_at(l, p.edge, t2);
                let (x, y) = (wx * s + sc.cam.x, wy * s + sc.cam.y);
                if x < -20.0 || x > sc.width + 20.0 || y < -20.0 || y > sc.height + 20.0 {
                    break;
                }
                let r = ((3.2 - f64::from(trail) * 0.45) * s.powf(0.6)).max(1.6);
                let alpha = (1.0 - f64::from(trail) * 0.2) * (p.power + 0.2).min(1.0);
                let col = sc.color(l, lit(82.0, 35.0), alpha, 0.0);
                if trail == 0 {
                    radial(
                        ctx,
                        x,
                        y,
                        0.0,
                        r * 2.6,
                        &[(0.0, col), (1.0, sc.color(l, 70.0, 0.0, 0.0))],
                    );
                    circle(ctx, x, y, r * 2.6);
                } else {
                    ctx.set_fill_style_str(&col);
                    circle(ctx, x, y, r);
                }
                ctx.fill();
            }
        }
    }
    let show_names = s > 2.2;
    let mut names: Vec<(String, f64, f64)> = Vec::new();
    for li in 0..sc.lobes.len() {
        let l = &sc.lobes[li];
        let sim = &l.sim;
        let (ox, oy, rs) = (l.cx * s + sc.cam.x, l.cy * s + sc.cam.y, sim.radius * s);
        if off_screen(sc, ox, oy, rs) {
            continue;
        }
        for i in 0..sim.n {
            let (ppx, ppy) = sc.pos(l, i);
            let (px, py) = (ox + (ppx - l.cx) * s, oy + (ppy - l.cy) * s);
            if px < -20.0 || px > sc.width + 20.0 || py < -20.0 || py > sc.height + 20.0 {
                continue;
            }
            #[expect(clippy::cast_precision_loss, reason = "link counts are small")]
            let deg = l.graph.nodes[i].deg as f64;
            let (z, gl, dim) = (sim.z[i], sim.glow[i], dimmed(li, i, 0.5));
            let r =
                ((2.4 + deg.sqrt().min(5.0) * 0.9) * s * (0.8 + z * 0.4) * 0.9 + gl * 1.5).max(1.5);
            let hue = project_hue(l.graph.nodes[i].gi);
            if r < 2.2 {
                ctx.set_fill_style_str(&sc.color(
                    l,
                    lit(70.0, 42.0),
                    (0.55 + 0.4 * z + gl) * dim,
                    hue,
                ));
                ctx.fill_rect(px - r, py - r, r * 2.0, r * 2.0);
                if gl > 0.05 {
                    ctx.set_fill_style_str(&sc.color(l, 75.0, gl * 0.35, hue));
                    circle(ctx, px, py, r * 3.0);
                    ctx.fill();
                }
                continue;
            }
            let halo = r * (2.2 + gl * 1.4);
            radial(
                ctx,
                px,
                py,
                r * 0.2,
                halo,
                &[
                    (
                        0.0,
                        sc.color(l, lit(78.0, 40.0), (0.5 + gl * 0.5) * dim, hue),
                    ),
                    (
                        0.35,
                        sc.color(l, lit(62.0, 45.0), (0.22 + gl * 0.4) * dim, hue),
                    ),
                    (1.0, sc.color(l, 60.0, 0.0, hue)),
                ],
            );
            circle(ctx, px, py, halo);
            ctx.fill();
            ctx.set_fill_style_str(&sc.color(
                l,
                if dark { 72.0 + gl * 20.0 } else { 42.0 },
                (0.75 + 0.25 * z) * dim,
                hue,
            ));
            circle(ctx, px, py, r);
            ctx.fill();
            if r > 5.0 {
                ctx.set_fill_style_str(&sc.color(l, lit(30.0, 85.0), 0.7 * dim, hue));
                circle(ctx, px - r * 0.12, py - r * 0.12, r * 0.38);
                ctx.fill();
            }
            if show_names && (deg >= 3.0 || s > 4.5) && names.len() < 500 {
                names.push((l.graph.nodes[i].name.clone(), px, py - r - 4.0 - 2.0 * s));
            }
        }
    }
    let _ = ctx.set_global_composite_operation("source-over");
    ctx.set_text_align("center");
    ctx.set_text_baseline("alphabetic");
    if !names.is_empty() {
        ctx.set_font("11px sans-serif");
        ctx.set_fill_style_str(&sc.fg);
        ctx.set_global_alpha(((s - 2.2) / 0.8).min(1.0));
        for (n, x, y) in &names {
            let _ = ctx.fill_text(n, *x, *y);
        }
        ctx.set_global_alpha(1.0);
    }
    for l in &sc.lobes {
        let sim = &l.sim;
        let (ox, oy, rs) = (l.cx * s + sc.cam.x, l.cy * s + sc.cam.y, sim.radius * s);
        if off_screen(sc, ox, oy, rs) {
            continue;
        }
        if s > 0.6 {
            ctx.set_font(&format!(
                "600 {:.1}px sans-serif",
                (11.0 * s).clamp(11.0, 22.0)
            ));
            ctx.set_fill_style_str(&sc.color(l, lit(80.0, 30.0), ((s - 0.6) * 1.2).min(0.75), 0.0));
            for gi in 0..sim.groups {
                if sim.gn[gi] >= 3.0
                    && let Some(name) = l.graph.project_names.get(gi)
                {
                    let _ = ctx.fill_text(
                        name,
                        ox + sim.gx[gi] / sim.gn[gi] * s,
                        oy + sim.gy[gi] / sim.gn[gi] * s * 1.2
                            - (sim.gn[gi].sqrt() * 11.0 + 10.0) * s * 0.9,
                    );
                }
            }
        }
        let far = s < 0.5;
        let mut size = if far {
            (0.5 / s * 14.0).clamp(18.0, 34.0)
        } else {
            (34.0 * s).clamp(15.0, 60.0)
        };
        #[expect(clippy::cast_precision_loss, reason = "name lengths are small")]
        let fit = (2.0 * rs + sc.gap * s - 8.0) / ((l.name.chars().count() + 3) as f64 * 0.6);
        size = size.min(fit.max(13.0));
        ctx.set_font(&format!("600 {size:.1}px sans-serif"));
        ctx.set_fill_style_str(&sc.color(l, lit(75.0, 35.0), 1.0, 0.0));
        let _ = ctx.fill_text(
            &format!("{}{}", l.name, if l.current { "  •" } else { "" }),
            ox,
            oy - rs * 1.25 - 8.0,
        );
        if size >= 16.0 {
            ctx.set_font("12px sans-serif");
            ctx.set_fill_style_str(&sc.fg);
            ctx.set_global_alpha(0.55);
            let _ = ctx.fill_text(&l.count_label, ox, oy - rs * 1.25 + 8.0);
            ctx.set_global_alpha(1.0);
        }
    }
    if let Some((li, i)) = sc.hover {
        let (hx, hy) = sc.pos(&sc.lobes[li], i);
        circle(ctx, hx * s + sc.cam.x, hy * s + sc.cam.y, 11.0);
        ctx.set_stroke_style_str(&sc.fg);
        ctx.set_line_width(1.5);
        ctx.stroke();
    }
}

/// One animation frame: simulate within a time budget, place the lobes, fit until the owner moves, step, draw.
fn frame(sc: &mut Scene, ctx: &Ctx) {
    let now = now_ms();
    let dt = ((now - sc.last_ms) / 1000.0).min(0.1);
    sc.last_ms = now;
    let start = now_ms();
    let mut busy = false;
    for _ in 0..4 {
        if now_ms() - start >= SIM_BUDGET_MS {
            break;
        }
        for l in &mut sc.lobes {
            if l.sim.alpha > 0.0 {
                l.sim.tick(&l.graph);
                busy = true;
            }
        }
    }
    if !sc.lobes.is_empty() {
        sc.layout();
        if !sc.moved_by_user && (busy || !sc.fitted) {
            sc.fit();
            sc.fitted = true;
        }
    }
    sc.step(dt);
    draw(sc, ctx);
}

fn css_var(name: &str) -> String {
    web_sys::window()
        .and_then(|w| {
            w.get_computed_style(&document().body()?.into())
                .ok()
                .flatten()
        })
        .and_then(|s| s.get_property_value(name).ok())
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

/// Which notes the graph shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Every vault.
    All,
    /// The active note and its neighbours.
    Local,
}

/// The canvas wheel handler, kept alive while the view is open.
type WheelHandler = Closure<dyn FnMut(web_sys::WheelEvent)>;

#[component]
pub fn GraphView(scope: Scope) -> impl IntoView {
    let local = scope == Scope::Local;
    let store = use_store();
    let canvas: NodeRef<html::Canvas> = NodeRef::new();
    let root: NodeRef<html::Div> = NodeRef::new();
    let info = RwSignal::new(store.t("graph.scanning"));
    let tip = RwSignal::new(None::<(f64, f64, String)>);
    let dark = document()
        .document_element()
        .and_then(|e| e.get_attribute("data-theme"))
        .as_deref()
        != Some("light");
    let scene = StoredValue::new_local(Scene {
        lobes: Vec::new(),
        pulses: Vec::new(),
        cam: Camera {
            scale: 0.3,
            x: 0.0,
            y: 0.0,
        },
        unit: 40.0,
        gap: DEFAULT_GAP,
        fitted: false,
        moved_by_user: false,
        fit_scale: MIN_ZOOM,
        hover: None,
        clock: 0.0,
        ambient: 0.0,
        last_ms: now_ms(),
        signals: true,
        press: None,
        width: 0.0,
        height: 0.0,
        dpr: 1.0,
        dark,
        bg: Some(css_var("--bg"))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                if dark {
                    "#1e1e1e".into()
                } else {
                    "#ffffff".into()
                }
            }),
        fg: Some(css_var("--fg"))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                if dark {
                    "#dcddde".into()
                } else {
                    "#222".into()
                }
            }),
        alive: true,
    });
    let resize = move || {
        let (Some(c), Some(r)) = (canvas.get_untracked(), root.get_untracked()) else {
            return;
        };
        let dpr = window().device_pixel_ratio();
        let (w, h) = (f64::from(r.client_width()), f64::from(r.client_height()));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "canvas pixel sizes"
        )]
        {
            c.set_width((w * dpr) as u32);
            c.set_height((h * dpr) as u32);
        }
        let _ = web_sys::HtmlElement::style(&c).set_property("width", &format!("{w}px"));
        let _ = web_sys::HtmlElement::style(&c).set_property("height", &format!("{h}px"));
        scene.update_value(|sc| {
            sc.width = w;
            sc.height = h;
            sc.dpr = dpr;
        });
    };
    fn schedule(scene: StoredValue<Scene, LocalStorage>, canvas: NodeRef<html::Canvas>) {
        request_animation_frame(move || {
            if !scene.try_with_value(|s| s.alive).unwrap_or(false) {
                return;
            }
            let ctx = canvas
                .get_untracked()
                .and_then(|c| c.get_context("2d").ok().flatten())
                .and_then(|c| c.dyn_into::<Ctx>().ok());
            if let Some(ctx) = ctx {
                let _ = scene.try_update_value(|sc| frame(sc, &ctx));
            }
            schedule(scene, canvas);
        });
    }
    // the wheel needs a listener that may prevent scrolling (not passive)
    let wheel: StoredValue<Option<WheelHandler>, LocalStorage> = StoredValue::new_local(None);
    Effect::new(move || {
        let Some(c) = canvas.get() else { return };
        resize();
        let handler =
            Closure::<dyn FnMut(web_sys::WheelEvent)>::new(move |e: web_sys::WheelEvent| {
                e.prevent_default();
                let (px, py) = (f64::from(e.offset_x()), f64::from(e.offset_y()));
                scene.update_value(|sc| {
                    let (wx, wy) = (
                        (px - sc.cam.x) / sc.cam.scale,
                        (py - sc.cam.y) / sc.cam.scale,
                    );
                    sc.cam.scale = (sc.cam.scale * (-e.delta_y() * 0.0015).exp())
                        .clamp((sc.fit_scale * 0.35).max(MIN_ZOOM), MAX_ZOOM);
                    sc.cam.x = px - wx * sc.cam.scale;
                    sc.cam.y = py - wy * sc.cam.scale;
                    sc.moved_by_user = true;
                });
            });
        let options = web_sys::AddEventListenerOptions::new();
        options.set_passive(false);
        let _ = c.add_event_listener_with_callback_and_add_event_listener_options(
            "wheel",
            handler.as_ref().unchecked_ref(),
            &options,
        );
        wheel.set_value(Some(handler));
        schedule(scene, canvas);
    });
    let resize_listener = window_event_listener(leptos::ev::resize, move |_| resize());
    let escape = window_event_listener(leptos::ev::keydown, move |e| {
        if e.key() == "Escape" && store.modal.with_untracked(Option::is_none) {
            store.view.set(None);
        }
    });
    on_cleanup(move || {
        scene.update_value(|s| s.alive = false);
        resize_listener.remove();
        escape.remove();
    });
    // read the vaults' graphs one by one; the local graph keeps one note's neighbourhood
    let target = if local {
        store.current_untracked_doc()
    } else {
        None
    };
    let current = store.current_vault.get_untracked();
    let all = store.vaults.get_untracked();
    let chosen: Vec<_> = match &target {
        Some(doc) => all
            .into_iter()
            .filter(|v| v.path == doc.vault.path)
            .collect(),
        None => all,
    };
    spawn_local(async move {
        let count = chosen.len();
        let mut total = 0;
        for (i, v) in chosen.into_iter().enumerate() {
            let mut g = engine::call_as::<Graph>("notes_graph", json!({"dir": v.path}))
                .await
                .unwrap_or_default();
            if let Some(doc) = &target {
                g = graph::neighbourhood(&g, &doc.rel, LOCAL_DEPTH);
            }
            #[expect(clippy::cast_precision_loss, reason = "vault indexes are small")]
            let (hue, seed) = (
                (i as f64 * HUE_STEP + HUE_START) % 360.0,
                i as f64 * 2.1 + 0.7,
            );
            total += g.nodes.len();
            let sim = Sim::new(&g, seed);
            let count_label = store.tp("graph.lobe_notes", &json!({"count": g.nodes.len()}));
            if !scene.try_with_value(|s| s.alive).unwrap_or(false) {
                return;
            }
            scene.update_value(|sc| {
                sc.lobes.push(Lobe {
                    current: v.path == current,
                    name: paths::basename(&v.path).to_string(),
                    count_label,
                    path: v.path.clone(),
                    hue,
                    seed,
                    graph: g,
                    sim,
                    cx: 0.0,
                    cy: 0.0,
                });
            });
            let done = i + 1;
            info.set(if done < count {
                format!("{} {done}/{count}", store.t("graph.scanning"))
            } else if local {
                store.tp("graph.local_count", &json!({"count": total}))
            } else {
                store.tp("graph.count", &json!({"vaults": count, "notes": total}))
            });
        }
        if target.is_some() {
            scene.update_value(|sc| {
                if sc.lobes.first().is_some_and(|l| l.sim.n > 0) {
                    sc.fire(0, 0, 1.0, Some(3));
                }
            });
        }
    });
    let pointer_down = move |e: web_sys::PointerEvent| {
        if let Some(c) = canvas.get_untracked() {
            let _ = c.set_pointer_capture(e.pointer_id());
        }
        scene.update_value(|sc| {
            sc.press = Some(Press {
                x: f64::from(e.client_x()),
                y: f64::from(e.client_y()),
                cam_x: sc.cam.x,
                cam_y: sc.cam.y,
                moved: false,
            })
        });
    };
    let pointer_move = move |e: web_sys::PointerEvent| {
        let (px, py) = (f64::from(e.offset_x()), f64::from(e.offset_y()));
        let (cx, cy) = (f64::from(e.client_x()), f64::from(e.client_y()));
        let hovered = scene.try_update_value(|sc| {
            if let Some(p) = sc.press.as_mut() {
                let (dx, dy) = (cx - p.x, cy - p.y);
                if dx.abs() + dy.abs() > DRAG_START {
                    p.moved = true;
                }
                if p.moved {
                    sc.cam.x = p.cam_x + dx;
                    sc.cam.y = p.cam_y + dy;
                    sc.moved_by_user = true;
                }
                return None;
            }
            sc.hover = sc.pick(px, py);
            sc.hover.map(|(li, i)| {
                let l = &sc.lobes[li];
                let n = &l.graph.nodes[i];
                let project = l.graph.project_names.get(n.gi).cloned().unwrap_or_default();
                format!("{}  —  {} / {project}  ({} sinaps)", n.name, l.name, n.deg)
            })
        });
        tip.set(hovered.flatten().map(|t| (px + 14.0, py + 14.0, t)));
    };
    let pointer_up = move |e: web_sys::PointerEvent| {
        let (px, py) = (f64::from(e.offset_x()), f64::from(e.offset_y()));
        let opened = scene.try_update_value(|sc| {
            let click = sc.press.take().is_some_and(|p| !p.moved);
            if !click {
                return None;
            }
            let (li, i) = sc.pick(px, py)?;
            sc.fire(li, i, 1.0, Some(3));
            let l = &sc.lobes[li];
            Some(paths::join(&l.path, &l.graph.nodes[i].rel))
        });
        if let Some(Some(abs)) = opened {
            store.view.set(None);
            store.open_note(abs);
        }
    };
    let double_click = move |e: web_sys::MouseEvent| {
        let (px, py) = (f64::from(e.offset_x()), f64::from(e.offset_y()));
        if let Some(Some(path)) =
            scene.try_update_value(|sc| sc.lobe_at(px, py).map(|li| sc.lobes[li].path.clone()))
        {
            store.current_vault.set(path);
            store.view.set(None);
        }
    };
    let title = store.t(if local {
        "bar.local_graph"
    } else {
        "graph.title"
    });
    view! {
        <div class="all-graph" node_ref=root>
            <div class="graph-bar">
                <b>{title}</b>
                <span class="graph-info">{move || info.get()}</span>
                <span class="graph-spacer"></span>
                <label><input type="checkbox" class="graph-signals" checked on:change=move |e| {
                    let on = event_target_checked(&e);
                    scene.update_value(|sc| {
                        sc.signals = on;
                        if !on {
                            sc.pulses.clear();
                        }
                    });
                }/>" "{store.t("graph.signals")}</label>
                <label>{store.t("graph.spacing")}" "<input type="range" min="40" max="500" value="90" class="graph-gap" on:input=move |e| {
                    let gap = event_target_value(&e).parse().unwrap_or(DEFAULT_GAP);
                    scene.update_value(|sc| sc.gap = gap);
                }/></label>
                <button class="graph-fit" on:click=move |_| scene.update_value(|sc| {
                    sc.moved_by_user = false;
                    sc.fitted = false;
                    sc.fit();
                })>{store.t("graph.fit")}</button>
                <button class="graph-close" aria-label=store.t("common.close") on:click=move |_| store.view.set(None)>{store.t("common.close")}</button>
            </div>
            <canvas class="graph-canvas" node_ref=canvas on:pointerdown=pointer_down on:pointermove=pointer_move on:pointerup=pointer_up on:dblclick=double_click></canvas>
            <div class="graph-tip" style=move || tip.get().map_or_else(|| "display:none".to_string(), |(x, y, _)| format!("display:block;left:{x}px;top:{y}px"))>
                {move || tip.get().map(|t| t.2).unwrap_or_default()}
            </div>
        </div>
    }
}

/// Opens the graph for the ribbon: a second press on the active graph opens or closes the files panel instead.
pub fn ribbon_press(store: Store) {
    if store.view.get_untracked() == Some(View::Graph) {
        store.toggle_panel(crate::store::Side::Left);
    } else {
        store.show_view(View::Graph);
    }
}
