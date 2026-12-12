//! The vault graph as a brain: a note is a neuron (a soma with branching dendrites), a link is an axon, a vault is
//! a lobe and a project a lobule inside it. This module holds the parts without drawing: the seeded random source,
//! the dendrite shapes, the force simulation that places the neurons, the brain outline the lobes sit in, and the
//! neighbourhood of one note for the local graph.

use serde::Deserialize;
use std::f64::consts::TAU;

/// A note in the `notes_graph` reply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Node {
    /// Vault-relative path.
    pub rel: String,
    /// Link key.
    #[serde(default)]
    pub key: String,
    /// Shown name.
    pub name: String,
    /// Number of links.
    #[serde(default)]
    pub deg: usize,
    /// Index of its project in `project_names`.
    #[serde(default)]
    pub gi: usize,
}

/// The `notes_graph` reply: notes, links as flat `[from, to, from, to, ...]` pairs, project names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Graph {
    /// The notes.
    #[serde(default)]
    pub nodes: Vec<Node>,
    /// Links as index pairs.
    #[serde(default)]
    pub edges: Vec<usize>,
    /// Project names by index.
    #[serde(default)]
    pub project_names: Vec<String>,
}

/// A small seeded random source (the same sequence for the same seed, so the brain looks the same each time).
#[derive(Debug, Clone)]
pub struct Rng(u32);

impl Rng {
    /// A source for a seed.
    #[must_use]
    pub fn new(seed: f64) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a seed is folded into 32 bits on purpose"
        )]
        let s = (seed.rem_euclid(f64::from(u32::MAX))) as u32;
        Self(s)
    }

    /// The next number in `[0, 1)`.
    pub fn sample(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

/// One dendrite segment: start, end (relative to the soma) and its width weight.
pub type Segment = [f64; 5];

/// The dendrites of a neuron: 3–6 branches around the soma, each forking twice; `bias` turns them away from the axon.
#[must_use]
pub fn dendrites(index: usize, degree: usize, bias: f64, seed: f64) -> Vec<Segment> {
    #[expect(clippy::cast_precision_loss, reason = "node indexes are small")]
    let mut r = Rng::new(seed + index as f64 * 7919.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small branch count"
    )]
    let n = 3 + (r.sample() * 3.0) as usize + (degree >> 2).min(2);
    let mut segs = Vec::new();
    for k in 0..n {
        #[expect(clippy::cast_precision_loss, reason = "small counts")]
        let a = bias
            + std::f64::consts::PI
            + (k as f64 + 0.5) / n as f64 * TAU
            + (r.sample() - 0.5) * 0.7;
        let len = 6.0 + r.sample() * 6.0;
        let (x1, y1) = (a.cos() * len * 0.55, a.sin() * len * 0.55);
        segs.push([0.0, 0.0, x1, y1, 1.0]);
        let a2 = a + (r.sample() - 0.5) * 0.5;
        let (x2, y2) = (x1 + a2.cos() * len * 0.5, y1 + a2.sin() * len * 0.5);
        segs.push([x1, y1, x2, y2, 0.7]);
        for side in [-1.0, 1.0] {
            let a3 = a2 + side * (0.5 + r.sample() * 0.4);
            let l3 = len * (0.3 + r.sample() * 0.25);
            segs.push([x2, y2, x2 + a3.cos() * l3, y2 + a3.sin() * l3, 0.45]);
        }
        if r.sample() < 0.5 {
            let a4 = a + if r.sample() < 0.5 { 0.9 } else { -0.9 };
            let l4 = len * 0.35;
            segs.push([x1, y1, x1 + a4.cos() * l4, y1 + a4.sin() * l4, 0.5]);
        }
    }
    segs
}

/// The force simulation of one vault's neurons.
#[derive(Debug, Clone)]
pub struct Sim {
    /// Neuron count.
    pub n: usize,
    /// Simulated positions.
    pub x: Vec<f64>,
    /// Simulated positions.
    pub y: Vec<f64>,
    vx: Vec<f64>,
    vy: Vec<f64>,
    /// Placed positions (spread evenly inside the lobe).
    pub px: Vec<f64>,
    /// Placed positions.
    pub py: Vec<f64>,
    /// Depth in `[0, 1)` (size and brightness).
    pub z: Vec<f64>,
    /// Phase of the slight sway.
    pub phase: Vec<f64>,
    /// Glow after firing.
    pub glow: Vec<f64>,
    /// Remaining motion (0: settled).
    pub alpha: f64,
    /// Lobe radius.
    pub radius: f64,
    /// Outgoing link indexes per neuron.
    pub out: Vec<Vec<usize>>,
    /// Incoming link indexes per neuron.
    pub inn: Vec<Vec<usize>>,
    /// Bend of each link.
    pub curve: Vec<f64>,
    /// Project count.
    pub groups: usize,
    /// Project centre sums and counts (lobules).
    pub gx: Vec<f64>,
    /// Project centre sums.
    pub gy: Vec<f64>,
    /// Project member counts.
    pub gn: Vec<f64>,
    /// Dendrites, made once the neurons settle.
    pub dendrites: Option<Vec<Vec<Segment>>>,
}

/// Simulation constants.
const CELL: f64 = 60.0;
const REPULSE: f64 = 260.0;
const REPULSE_RANGE2: f64 = 3600.0;
const LINK_LENGTH: f64 = 38.0;
const LINK_PULL: f64 = 0.03;
const LOBULE_PULL: f64 = 0.035;
const DAMPING: f64 = 0.82;
const SETTLED: f64 = 0.012;

impl Sim {
    /// A simulation with scattered starting positions.
    #[must_use]
    pub fn new(g: &Graph, seed: f64) -> Self {
        let n = g.nodes.len();
        #[expect(clippy::cast_precision_loss, reason = "node counts are far below 2^52")]
        let spread = ((n + 1) as f64).sqrt() * 14.0 + 10.0;
        let mut r = Rng::new(seed * 1000.0 + 7.0);
        let (mut x, mut y, mut z, mut phase) =
            (vec![0.0; n], vec![0.0; n], vec![0.0; n], vec![0.0; n]);
        for i in 0..n {
            let a = r.sample() * TAU;
            let d = r.sample().sqrt() * spread;
            x[i] = a.cos() * d;
            y[i] = a.sin() * d;
            z[i] = r.sample();
            phase[i] = r.sample() * TAU;
        }
        let (mut out, mut inn) = (vec![Vec::new(); n], vec![Vec::new(); n]);
        for (e, pair) in g.edges.as_chunks::<2>().0.iter().enumerate() {
            if pair[0] < n && pair[1] < n {
                out[pair[0]].push(e);
                inn[pair[1]].push(e);
            }
        }
        let curve = (0..g.edges.len() / 2)
            .map(|_| (r.sample() - 0.5) * 0.5)
            .collect();
        let groups = g
            .project_names
            .len()
            .max(g.nodes.iter().map(|n| n.gi + 1).max().unwrap_or(0));
        Self {
            n,
            x,
            y,
            vx: vec![0.0; n],
            vy: vec![0.0; n],
            px: vec![0.0; n],
            py: vec![0.0; n],
            z,
            phase,
            glow: vec![0.0; n],
            alpha: 1.0,
            radius: 40.0,
            out,
            inn,
            curve,
            groups,
            gx: vec![0.0; groups],
            gy: vec![0.0; groups],
            gn: vec![0.0; groups],
            dendrites: None,
        }
    }

    /// One step: repulsion between near neurons, links as springs, a pull toward each project's centre and the
    /// middle; then the placed positions spread the neurons evenly inside the lobe.
    pub fn tick(&mut self, g: &Graph) {
        let n = self.n;
        if n == 0 {
            return;
        }
        let al = self.alpha;
        let mut grid: std::collections::HashMap<(i64, i64), Vec<usize>> =
            std::collections::HashMap::new();
        #[expect(
            clippy::cast_possible_truncation,
            reason = "grid cells of on-screen positions"
        )]
        let cell = |v: f64| (v / CELL).floor() as i64;
        for i in 0..n {
            grid.entry((cell(self.x[i]), cell(self.y[i])))
                .or_default()
                .push(i);
        }
        for i in 0..n {
            let (cx, cy) = (cell(self.x[i]), cell(self.y[i]));
            let (mut fx, mut fy) = (0.0, 0.0);
            for ox in -1..=1 {
                for oy in -1..=1 {
                    let Some(c) = grid.get(&(cx + ox, cy + oy)) else {
                        continue;
                    };
                    for &j in c {
                        if j == i {
                            continue;
                        }
                        let (mut dx, mut dy) = (self.x[i] - self.x[j], self.y[i] - self.y[j]);
                        let mut d2 = dx * dx + dy * dy;
                        if d2 > REPULSE_RANGE2 {
                            continue;
                        }
                        if d2 < 0.01 {
                            // two neurons on one spot: push apart in a fixed direction by their order
                            dx = if i < j { 0.5 } else { -0.5 };
                            dy = 0.25;
                            d2 = 0.5;
                        }
                        let f = REPULSE / d2;
                        fx += dx * f;
                        fy += dy * f;
                    }
                }
            }
            self.vx[i] += fx * al;
            self.vy[i] += fy * al;
        }
        for pair in g.edges.as_chunks::<2>().0 {
            let (a, b) = (pair[0], pair[1]);
            if a >= n || b >= n {
                continue;
            }
            let (ex, ey) = (self.x[b] - self.x[a], self.y[b] - self.y[a]);
            let d = (ex * ex + ey * ey).sqrt().max(1.0);
            let sf = (d - LINK_LENGTH) * LINK_PULL * al / d;
            self.vx[a] += ex * sf;
            self.vy[a] += ey * sf;
            self.vx[b] -= ex * sf;
            self.vy[b] -= ey * sf;
        }
        self.gx.fill(0.0);
        self.gy.fill(0.0);
        self.gn.fill(0.0);
        for i in 0..n {
            let gi = g.nodes[i].gi.min(self.groups.saturating_sub(1));
            self.gx[gi] += self.x[i];
            self.gy[gi] += self.y[i];
            self.gn[gi] += 1.0;
        }
        let (mut mx, mut my) = (0.0, 0.0);
        for i in 0..n {
            let gi = g.nodes[i].gi.min(self.groups.saturating_sub(1));
            if self.gn[gi] > 1.0 {
                self.vx[i] += (self.gx[gi] / self.gn[gi] - self.x[i]) * LOBULE_PULL * al;
                self.vy[i] += (self.gy[gi] / self.gn[gi] - self.y[i]) * LOBULE_PULL * al;
            }
            let gravity = if g.nodes[i].deg > 0 { 0.012 } else { 0.05 };
            self.vx[i] -= self.x[i] * gravity * al;
            self.vy[i] -= self.y[i] * gravity * al;
            self.vx[i] *= DAMPING;
            self.vy[i] *= DAMPING;
            self.x[i] += self.vx[i];
            self.y[i] += self.vy[i];
            mx += self.x[i];
            my += self.y[i];
        }
        #[expect(clippy::cast_precision_loss, reason = "node counts are far below 2^52")]
        let count = n as f64;
        mx /= count;
        my /= count;
        let mut rs = vec![0.0; n];
        for i in 0..n {
            self.x[i] -= mx;
            self.y[i] -= my;
            rs[i] = self.x[i] * self.x[i] + self.y[i] * self.y[i];
        }
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|p, q| rs[*p].total_cmp(&rs[*q]));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "the 90th percentile index"
        )]
        let p90 = ((n as f64 * 0.9) as usize).min(n - 1);
        let rc = rs[order[p90]].sqrt() * 1.12 + 28.0;
        self.radius = rc;
        for (q, &i) in order.iter().enumerate() {
            let rr = rs[i].sqrt().max(1.0);
            #[expect(clippy::cast_precision_loss, reason = "small counts")]
            let even = rc * 0.97 * ((q as f64 + 0.5) / count).sqrt();
            let k = (rr * 0.35 + even * 0.65) / rr;
            self.px[i] = self.x[i] * k;
            self.py[i] = self.y[i] * k * 1.2;
        }
        self.alpha = (al * 0.985 - 0.0004).max(0.0);
        if self.alpha < SETTLED {
            self.alpha = 0.0;
        }
    }
}

/// The brain's side view outline control points (front on the left), in unit coordinates.
const CORTEX: [[f64; 2]; 18] = [
    [-1.0, 0.02],
    [-0.93, -0.3],
    [-0.74, -0.58],
    [-0.42, -0.8],
    [-0.02, -0.9],
    [0.4, -0.84],
    [0.76, -0.62],
    [0.97, -0.28],
    [1.02, 0.08],
    [0.93, 0.34],
    [0.74, 0.46],
    [0.5, 0.42],
    [0.3, 0.5],
    [0.08, 0.5],
    [-0.14, 0.62],
    [-0.46, 0.62],
    [-0.76, 0.5],
    [-0.93, 0.3],
];
/// Curve points between two outline control points.
const OUTLINE_STEPS: usize = 12;
/// Preferred lobe places, biggest vault first.
const SLOTS: [[f64; 2]; 7] = [
    [0.02, -0.18],
    [-0.56, -0.16],
    [0.6, -0.16],
    [-0.36, 0.3],
    [0.1, -0.62],
    [-0.62, 0.22],
    [0.32, 0.12],
];

/// A closed Catmull-Rom curve through points.
#[must_use]
pub fn spline(pts: &[[f64; 2]], steps: usize) -> Vec<[f64; 2]> {
    let n = pts.len();
    if n < 2 {
        return pts.to_vec();
    }
    let mut out = Vec::new();
    for i in 0..n {
        let p0 = pts[(i + n - 1) % n];
        let (p1, p2) = (pts[i], pts[(i + 1) % n]);
        let p3 = pts[(i + 2) % n];
        for k in 0..steps {
            #[expect(clippy::cast_precision_loss, reason = "small step counts")]
            let t = k as f64 / steps as f64;
            let (t2, t3) = (t * t, t * t * t);
            let f = |a: usize| {
                0.5 * ((2.0 * p1[a])
                    + (-p0[a] + p2[a]) * t
                    + (2.0 * p0[a] - 5.0 * p1[a] + 4.0 * p2[a] - p3[a]) * t2
                    + (-p0[a] + 3.0 * p1[a] - 3.0 * p2[a] + p3[a]) * t3)
            };
            out.push([f(0), f(1)]);
        }
    }
    out
}

/// The brain outline.
#[must_use]
pub fn outline() -> Vec<[f64; 2]> {
    spline(&CORTEX, OUTLINE_STEPS)
}

/// Whether a point lies inside a closed polygon.
#[must_use]
pub fn inside(poly: &[[f64; 2]], x: f64, y: f64) -> bool {
    let mut c = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            c = !c;
        }
        j = i;
    }
    c
}

/// Lobe places for `n` vaults: the fixed slots, then random places inside the brain away from the others.
#[must_use]
pub fn slots(n: usize, poly: &[[f64; 2]]) -> Vec<[f64; 2]> {
    const TRIES: usize = 5000;
    const SPACING: f64 = 0.3;
    let mut out: Vec<[f64; 2]> = SLOTS.iter().take(n).copied().collect();
    let mut r = Rng::new(5.0);
    let mut tries = 0;
    while out.len() < n && tries < TRIES {
        tries += 1;
        let (x, y) = (r.sample() * 1.8 - 0.9, r.sample() * 1.3 - 0.75);
        if inside(poly, x, y)
            && inside(poly, x * 1.12, y * 1.12)
            && out.iter().all(|o| (o[0] - x).hypot(o[1] - y) > SPACING)
        {
            out.push([x, y]);
        }
    }
    while out.len() < n {
        out.push([0.0, 0.0]);
    }
    out
}

/// Lobe centres (in world units) for vaults of the given radii, and the brain's unit scale: the scale grows until
/// every lobe fits inside the outline without touching another.
#[must_use]
pub fn lobe_layout(radii: &[f64], gap: f64) -> (Vec<[f64; 2]>, f64) {
    const ROUNDS: usize = 400;
    const GROWTH: f64 = 1.025;
    const PROBES: usize = 16;
    let poly = outline();
    let mut order: Vec<usize> = (0..radii.len()).collect();
    order.sort_by(|a, b| radii[*b].total_cmp(&radii[*a]));
    let places = slots(order.len(), &poly);
    let reach = |i: usize| radii[order[i]] * 1.3 + gap * 0.35;
    let mut unit = 40.0;
    for _ in 0..ROUNDS {
        let mut ok = true;
        'check: for i in 0..order.len() {
            for j in i + 1..order.len() {
                if (places[i][0] - places[j][0]).hypot(places[i][1] - places[j][1]) * unit
                    < reach(i) + reach(j)
                {
                    ok = false;
                    break 'check;
                }
            }
            for a in 0..PROBES {
                #[expect(clippy::cast_precision_loss, reason = "a small probe count")]
                let th = a as f64 / PROBES as f64 * TAU;
                let (px, py) = (
                    (places[i][0] * unit + th.cos() * reach(i)) / unit,
                    (places[i][1] * unit + th.sin() * reach(i)) / unit,
                );
                if !inside(&poly, px, py) {
                    ok = false;
                    break 'check;
                }
            }
        }
        if ok {
            break;
        }
        unit *= GROWTH;
    }
    let mut centres = vec![[0.0, 0.0]; radii.len()];
    for (slot, &v) in order.iter().enumerate() {
        centres[v] = [places[slot][0] * unit, places[slot][1] * unit];
    }
    (centres, unit)
}

/// The links around one note up to `depth` steps; the note itself comes first.
#[must_use]
pub fn neighbourhood(g: &Graph, rel: &str, depth: usize) -> Graph {
    let Some(centre) = g.nodes.iter().position(|n| n.rel == rel) else {
        return Graph {
            project_names: g.project_names.clone(),
            ..Graph::default()
        };
    };
    let n = g.nodes.len();
    let mut adjacent = vec![Vec::new(); n];
    for pair in g.edges.as_chunks::<2>().0 {
        if pair[0] < n && pair[1] < n {
            adjacent[pair[0]].push(pair[1]);
            adjacent[pair[1]].push(pair[0]);
        }
    }
    let mut dist = vec![usize::MAX; n];
    dist[centre] = 0;
    let mut queue = std::collections::VecDeque::from([centre]);
    while let Some(x) = queue.pop_front() {
        if dist[x] >= depth {
            continue;
        }
        for &y in &adjacent[x] {
            if dist[y] == usize::MAX {
                dist[y] = dist[x] + 1;
                queue.push_back(y);
            }
        }
    }
    let mut ids: Vec<usize> = (0..n).filter(|i| dist[*i] != usize::MAX).collect();
    ids.sort_by_key(|i| (*i != centre, dist[*i], *i));
    let mut remap = vec![usize::MAX; n];
    for (new, &old) in ids.iter().enumerate() {
        remap[old] = new;
    }
    let mut nodes: Vec<Node> = ids
        .iter()
        .map(|&o| Node {
            deg: 0,
            ..g.nodes[o].clone()
        })
        .collect();
    let mut edges = Vec::new();
    for pair in g.edges.as_chunks::<2>().0 {
        let (a, b) = (pair[0], pair[1]);
        if a < n && b < n && remap[a] != usize::MAX && remap[b] != usize::MAX {
            edges.extend([remap[a], remap[b]]);
            nodes[remap[a]].deg += 1;
            nodes[remap[b]].deg += 1;
        }
    }
    Graph {
        nodes,
        edges,
        project_names: g.project_names.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(n: usize) -> Graph {
        let nodes = (0..n)
            .map(|i| Node {
                rel: format!("n{i}.md"),
                name: format!("n{i}"),
                deg: 1,
                ..Node::default()
            })
            .collect();
        let edges = (0..n.saturating_sub(1)).flat_map(|i| [i, i + 1]).collect();
        Graph {
            nodes,
            edges,
            project_names: vec!["P".into()],
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_sequence() {
        let (mut a, mut b) = (Rng::new(7.0), Rng::new(7.0));
        let xs: Vec<f64> = (0..5).map(|_| a.sample()).collect();
        assert_eq!(xs, (0..5).map(|_| b.sample()).collect::<Vec<_>>());
        assert!(xs.iter().all(|x| (0.0..1.0).contains(x)));
        assert!(!dendrites(3, 4, 0.0, 1.0).is_empty());
    }

    #[test]
    fn the_simulation_settles() {
        let g = chain(30);
        let mut s = Sim::new(&g, 0.7);
        for _ in 0..1000 {
            s.tick(&g);
        }
        assert!(s.alpha == 0.0, "it comes to rest");
        assert!(s.radius > 28.0 && s.px.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn lobes_fit_inside_the_brain() {
        let poly = outline();
        assert!(inside(&poly, 0.0, 0.0) && !inside(&poly, 2.0, 0.0));
        let (centres, unit) = lobe_layout(&[60.0, 40.0, 30.0], 90.0);
        assert_eq!(centres.len(), 3);
        assert!(unit >= 40.0);
    }

    #[test]
    fn the_neighbourhood_starts_with_the_note() {
        let g = chain(10);
        let near = neighbourhood(&g, "n5.md", 2);
        assert_eq!(near.nodes[0].rel, "n5.md");
        assert_eq!(near.nodes.len(), 5, "two steps each way along the chain");
        assert_eq!(near.edges.len(), 8);
        assert!(neighbourhood(&g, "missing.md", 2).nodes.is_empty());
    }
}
