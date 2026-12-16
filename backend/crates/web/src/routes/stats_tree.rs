//! # Stats Tree
//!
//! Index tree on `/stats`, its height follows the index size on a log scale.
//!
//! ## Architecture
//!
//! 1. [**Grow**:][height_m] Documents → tree height in metres.
//! 2. [**Frame**:][scene] Camera keeps the tree on screen, lifts the planet into view once it's small.
//! 3. [**Place**:][scene] Clouds, mountains, orbits and [roots] in scene units.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2026-12-13
//! * Last Modified: 2026-12-13
//!
//! ## Planned Improvements
//!
//! - [ ] None

use serde_json::{Value, json};

/// Scene width in SVG units.
const SCENE_W: f64 = 2400.0;
/// Scene height in SVG units.
const SCENE_H: f64 = 1000.0;
/// Where the tree base sits while the planet is too big to show whole.
const GROUND_Y: f64 = 950.0;
/// On screen tree height once it outgrows [MIN_VIEW_M].
const TREE_PX: f64 = 720.0;
/// Smallest view height in metres, keeps young trees small in the frame.
const MIN_VIEW_M: f64 = 45.0;
/// Planet radius, m.
const PLANET_R: f64 = 6_371_000.0;
/// Upper edge of the atmosphere, m.
const KARMAN: f64 = 100_000.0;
/// Space station orbit, m.
const LEO: f64 = 400_000.0;
/// Geostationary orbit, m.
const GEO: f64 = 35_786_000.0;
/// Moon distance from the planet centre, m.
const MOON_DIST: f64 = 384_400_000.0;
/// Moon radius, m.
const MOON_R: f64 = 1_737_000.0;
/// Above this planet radius on screen the ground is drawn flat.
const FLAT_RS: f64 = 2.0e6;

/// Documents → tree height in metres, interpolated on log-log.
const GROWTH: [(f64, f64); 9] = [
    (1e6, 0.3),
    (1e7, 1.5),
    (1e8, 8.0),
    (5e8, 60.0),
    (1e9, 3_000.0),
    (1e10, 110_000.0),
    (2e10, 500_000.0),
    (5e10, 2.0e7),
    (1e11, 2.0e8),
];

/// Index milestones: documents, short label, what the tree looks like.
const MILESTONES: [(u64, &str, &str); 7] = [
    (100_000_000, "100M", "Tiny tree"),
    (500_000_000, "500M", "Serious tree"),
    (1_000_000_000, "1B", "Reaching the clouds"),
    (10_000_000_000, "10B", "Reaching space"),
    (20_000_000_000, "20B", "In orbit"),
    (50_000_000_000, "50B", "Continental roots"),
    (100_000_000_000, "100B", "Planet seed"),
];

/// Altitudes of the sky gradient stops in metres, colours are in the stylesheet.
const SKY: [f64; 6] = [0.0, 2_000.0, 10_000.0, 30_000.0, 60_000.0, KARMAN];

/// Tree height in metres for `docs` documents.
fn height_m(docs: u64) -> f64 {
    let d = docs as f64;
    let (d_first, h_first) = GROWTH[0];
    if d <= d_first {
        return (h_first * d / d_first).max(0.08);
    }
    let seg = GROWTH
        .windows(2)
        .find(|p| d <= p[1].0)
        .unwrap_or(&GROWTH[GROWTH.len() - 2..]);
    let ((d0, h0), (d1, h1)) = (seg[0], seg[1]);
    let t = (d.min(1e12).ln() - d0.ln()) / (d1.ln() - d0.ln());
    (h0.ln() + t * (h1.ln() - h0.ln())).exp()
}

fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Deterministic noise in [0, 1), so the scene stays the same between visits.
fn rnd(i: u64, salt: u64) -> f64 {
    let mut z = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ salt.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// World metres → scene units, tree base at (`bx`, `by`).
struct Cam {
    s: f64,
    bx: f64,
    by: f64,
    rs: f64,
}

impl Cam {
    /// Scene point `alt` metres above the surface, `x` metres along it from the tree.
    fn at(&self, x: f64, alt: f64) -> Option<(f64, f64)> {
        let dx = x * self.s;
        if dx.abs() >= self.rs {
            return None;
        }
        let sag = dx * dx / (self.rs + (self.rs * self.rs - dx * dx).sqrt());
        Some((self.bx + dx, self.by + sag - alt * self.s))
    }

    /// Scene point at angle `theta` from the tree and `r` metres from the planet centre.
    fn polar(&self, theta: f64, r: f64) -> (f64, f64) {
        let half = (theta / 2.0).sin();
        let drop = (PLANET_R - r) + r * 2.0 * half * half;
        (self.bx + r * self.s * theta.sin(), self.by + drop * self.s)
    }

    /// A shape drawn in a 100×100 box, bottom centre at its anchor.
    fn sprite(&self, x: f64, alt: f64, w: f64, h: f64, min_px: f64) -> Option<(String, f64)> {
        let (sx, sy) = self.at(x, alt)?;
        let (pw, ph) = (w * self.s, h * self.s);
        let off_x = sx + pw / 2.0 < -300.0 || sx - pw / 2.0 > SCENE_W + 300.0;
        let off_y = sy < -50.0 || sy - ph > SCENE_H + 50.0;
        if pw.max(ph) < min_px || off_x || off_y {
            return None;
        }
        let t = format!(
            "translate({:.1} {:.1}) scale({:.5} {:.5})",
            sx,
            sy,
            pw / 100.0,
            ph / 100.0
        );
        Some((t, pw.max(ph)))
    }
}

/// Root tendrils hugging the surface, wrapping the planet once it gets small.
fn roots(cam: &Cam, h: f64) -> Vec<String> {
    const FRAC: [f64; 9] = [0.10, 0.14, 0.18, 0.22, 0.26, 0.30, 0.34, 0.38, 0.42];
    FRAC.iter()
        .enumerate()
        .map(|(i, frac)| {
            let side = if i % 2 == 0 { 1.0 } else { -1.0 };
            let len = (h * frac).min((1.6 + frac * 3.0) * PLANET_R);
            let w0 = (0.03 * h).min(0.22 * PLANET_R) * (1.0 - i as f64 * 0.05);
            let theta0 = side * 0.02 * h * (0.4 + rnd(i as u64, 11) * 0.6) / PLANET_R;
            let wobble = rnd(i as u64, 12) * 6.0;
            let n = 20;
            let mut outer = Vec::with_capacity(n + 1);
            let mut inner = Vec::with_capacity(n + 1);
            for j in 0..=n {
                let t = j as f64 / n as f64;
                let theta = theta0 + side * t * len / PLANET_R;
                let w = w0 * (1.0 - t).powf(1.6) * (1.0 + 0.15 * (t * 9.0 + wobble).sin());
                outer.push(cam.polar(theta, PLANET_R + w));
                inner.push(cam.polar(theta, PLANET_R - 0.35 * w));
            }
            let mut d = String::with_capacity(16 * (2 * n + 2));
            for (k, (x, y)) in outer.iter().chain(inner.iter().rev()).enumerate() {
                d.push_str(if k == 0 { "M" } else { "L" });
                d.push_str(&format!("{x:.1} {y:.1}"));
            }
            d.push('Z');
            d
        })
        .collect()
}

/// Everything the `/stats` template needs to draw the tree for an index of `docs` documents.
pub fn scene(docs: u64) -> Value {
    let h = height_m(docs);

    let k = 2.0 * PLANET_R / h;
    let lifted = smoothstep(1.2, 0.6, k);
    let tree_px = TREE_PX / (1.0 + lifted * k);
    let s = tree_px / h.max(MIN_VIEW_M);
    let rs = PLANET_R * s;
    let lift = lifted * (2.0 * rs + 30.0);
    let cam = Cam {
        s,
        bx: SCENE_W / 2.0,
        by: GROUND_Y - lift,
        rs,
    };
    let round = rs < FLAT_RS;
    let (cx, cy) = (cam.bx, cam.by + rs);

    let sky_r = (PLANET_R + KARMAN) * s;
    let sky_stops: Vec<Value> = SKY
        .iter()
        .enumerate()
        .map(|(i, alt)| {
            let off = if round {
                (PLANET_R + alt) / (PLANET_R + KARMAN)
            } else {
                alt / KARMAN
            };
            json!({ "off": format!("{off:.6}"), "i": i })
        })
        .collect();
    let hero_alt = (cam.by - 150.0) / s;
    let dark_sky = hero_alt > 8_000.0;

    let orbital = smoothstep(3.5, 5.3, h.log10());
    let mix = |a: [u8; 3], b: [u8; 3]| -> String {
        let c: Vec<u8> = a
            .iter()
            .zip(b.iter())
            .map(|(x, y)| (*x as f64 + (*y as f64 - *x as f64) * orbital).round() as u8)
            .collect();
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    };
    let ground = mix([0x5c, 0x9e, 0x46], [0x3b, 0x78, 0x6e]);
    let ground_dark = mix([0x3f, 0x76, 0x31], [0x1f, 0x4e, 0x5e]);
    let planet_detail = smoothstep(25_000.0, 4_000.0, rs);
    let halo = smoothstep(4_000.0, 1_200.0, rs);
    let haze_w = 1_500.0 * s;
    let haze = 0.5 * smoothstep(1.0, 6.0, haze_w) * smoothstep(60.0, 25.0, haze_w);

    let mut hills = Vec::new();
    for i in 0..12u64 {
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        let x = side * (60.0 + rnd(i, 1) * 840.0);
        let hh = 6.0 + rnd(i, 2) * 16.0;
        let w = hh * (8.0 + rnd(i, 3) * 6.0);
        if let Some((t, _)) = cam.sprite(x, 0.0, w, hh, 4.0) {
            hills.push(json!({ "t": t, "far": i % 3 == 0 }));
        }
    }

    let mut mountains = Vec::new();
    for i in 0..16u64 {
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        let x = side * (1_800.0 + rnd(i, 4).powf(1.6) * 40_000.0);
        let hh = 1_200.0 + rnd(i, 5) * 1_800.0;
        let w = hh * (2.6 + rnd(i, 6));
        if let Some((t, px)) = cam.sprite(x, 0.0, w, hh, 3.0)
            && px < 2_600.0
        {
            mountains.push(json!({ "t": t, "far": i % 3 == 1 }));
        }
    }

    let mut firs = Vec::new();
    for i in 0..16u64 {
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        let fh = 1.5 + rnd(i, 7) * 3.5;
        let x = side * (3.5 + rnd(i, 8) * 70.0);
        if x.abs() - fh * 0.25 < 0.24 * h {
            continue;
        }
        if let Some((t, _)) = cam.sprite(x, 0.0, fh * 0.5, fh, 3.0) {
            firs.push(json!({ "t": t }));
        }
    }

    let hiker = cam
        .sprite((0.24 * h + 1.5).max(2.5), 0.0, 0.6, 1.75, 4.0)
        .map(|(t, _)| t);

    let mut birds = Vec::new();
    for i in 0..7u64 {
        let x = -70.0 + rnd(i, 9) * 140.0;
        let alt = 25.0 + rnd(i, 10) * 95.0;
        if let Some((t, _)) = cam.sprite(x, alt, 0.9, 0.9, 3.0) {
            birds.push(json!({ "t": t, "d": i % 4 }));
        }
    }

    let cloud_layer =
        |n: u64, spread: f64, alt: (f64, f64), w: (f64, f64), ratio: f64, op: f64, salt: u64| {
            let mut out = Vec::new();
            for i in 0..n {
                let x = (rnd(i, salt) * 2.0 - 1.0) * spread;
                let a = alt.0 + rnd(i, salt + 1) * (alt.1 - alt.0);
                let cw = w.0 + rnd(i, salt + 2) * (w.1 - w.0);
                if let Some((t, px)) = cam.sprite(x, a, cw, cw * ratio, 6.0) {
                    let o = op * smoothstep(6.0, 30.0, px);
                    out.push(json!({ "t": t, "o": format!("{o:.2}"), "d": i % 4 }));
                }
            }
            out
        };
    let clouds_back = cloud_layer(
        16,
        12_000.0,
        (1_500.0, 2_700.0),
        (900.0, 2_500.0),
        0.42,
        0.95,
        20,
    );
    let clouds_front = cloud_layer(
        7,
        3_000.0,
        (1_700.0, 2_300.0),
        (700.0, 1_500.0),
        0.42,
        0.85,
        30,
    );
    let cirrus = cloud_layer(
        6,
        30_000.0,
        (8_000.0, 10_000.0),
        (3_000.0, 6_000.0),
        0.12,
        0.6,
        40,
    );

    let ring = |alt: f64, label: &str| -> Value {
        let r = (PLANET_R + alt) * s;
        let top = cy - r;
        let visible = round && top > -60.0 && r - rs >= 10.0;
        let (lx, ly) = if r < 600.0 {
            (cx + r * 0.72 + 12.0, cy + r * 0.72 + 16.0)
        } else {
            (cam.bx + 150.0, top - 8.0)
        };
        json!({
            "show": visible,
            "r": format!("{r:.1}"),
            "label": label,
            "label_show": visible && r - rs >= 40.0,
            "lx": format!("{lx:.1}"),
            "ly": format!("{ly:.1}"),
            "sat": format!("{:.1}", top),
        })
    };

    let moon_r = (MOON_R * s).max(3.0);
    let moon_a: f64 = 28.0_f64.to_radians();
    let (mx, my) = (
        cx + MOON_DIST * s * moon_a.sin(),
        cy - MOON_DIST * s * moon_a.cos(),
    );
    let moon_show = round && my + moon_r > 0.0 && mx - moon_r < SCENE_W;

    let stars: Vec<Value> = (0..150u64)
        .map(|i| {
            json!({
                "x": format!("{:.1}", rnd(i, 50) * SCENE_W),
                "y": format!("{:.1}", rnd(i, 51) * SCENE_H),
                "r": format!("{:.2}", 0.6 + rnd(i, 52).powi(3) * 1.8),
                "tw": i % 5,
            })
        })
        .collect();

    let next = MILESTONES.iter().position(|(d, _, _)| docs < *d);
    let (next_label, next_name, next_pct) = match next {
        Some(i) => {
            let prev = if i == 0 { 0 } else { MILESTONES[i - 1].0 };
            let (goal, label, name) = MILESTONES[i];
            let pct = docs.saturating_sub(prev) as f64 / (goal - prev) as f64 * 100.0;
            (label, name, pct.clamp(0.0, 100.0))
        }
        None => ("", "", 100.0),
    };

    json!({
        "docs_aria": docs,
        "dark": dark_sky,
        "round": round,
        "bx": format!("{:.1}", cam.bx),
        "by": format!("{:.1}", cam.by),
        "ground_y2": format!("{:.1}", cam.by + 70.0),
        "tree": format!(
            "translate({:.1} {:.1}) scale({:.6})",
            cam.bx,
            cam.by,
            s * h / 1000.0
        ),
        "tip_glow": h >= 3_000.0,
        "sky": {
            "stops": sky_stops,
            "r": format!("{sky_r:.1}"),
            "y1": format!("{:.1}", cam.by),
            "y2": format!("{:.1}", cam.by - KARMAN * s),
        },
        "planet": {
            "cx": format!("{cx:.1}"),
            "cy": format!("{cy:.1}"),
            "r": format!("{rs:.1}"),
            "fill": ground,
            "fill_dark": ground_dark,
            "detail": planet_detail > 0.0,
            "detail_o": format!("{planet_detail:.2}"),
            "detail_t": format!("translate({cx:.1} {cy:.1}) scale({:.5})", rs / 100.0),
            "halo": halo > 0.0,
            "halo_o": format!("{halo:.2}"),
            "halo_r": format!("{:.1}", rs * 1.18 + 6.0),
        },
        "roots": roots(&cam, h),
        "hills": hills,
        "mountains": mountains,
        "firs": firs,
        "hiker": hiker,
        "birds": birds,
        "clouds_back": clouds_back,
        "clouds_front": clouds_front,
        "cirrus": cirrus,
        "haze": {
            "show": round && haze > 0.0,
            "r": format!("{:.1}", (PLANET_R + 2_200.0) * s),
            "w": format!("{haze_w:.1}"),
            "o": format!("{haze:.2}"),
        },
        "karman": ring(KARMAN, "100 km · edge of space"),
        "leo": ring(LEO, "400 km · space station orbit"),
        "geo": ring(GEO, "35,786 km · geostationary orbit"),
        "moon": {
            "show": moon_show,
            "x": format!("{mx:.1}"),
            "y": format!("{my:.1}"),
            "r": format!("{moon_r:.1}"),
        },
        "stars": stars,
        "next_label": next_label,
        "next_name": next_name,
        "next_pct": format!("{next_pct:.1}"),
        "next_bar": format!("{:.1}", next_pct.max(1.0)),
        "all_reached": next.is_none(),
    })
}
