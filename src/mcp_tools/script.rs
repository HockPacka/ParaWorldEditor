//! Scripts that build a piece of ground at once: heights, textures, colour and objects.
//! They calculate with fields, a number for every place of an area, so a mountain and the
//! soil in its folds come from the same form. One run is one step of the undo history.
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use rhai::{Array, Dynamic, Engine, EvalAltResult, FLOAT, INT, Scope};
use serde_json::{Value, json};

use super::{World, form, masks, text, tool, within};
use crate::area_ops::{self, Heights, Key};
use crate::mcp::Answer;
use crate::prop_edit::Pose;
use crate::room::Room;

type Done = Result<(Answer, Option<&'static str>), String>;
type Res<T> = Result<T, Box<EvalAltResult>>;
type Texel = [(u32, f32); 4];

/// Places one script may calculate with.
const MOST: usize = 1_400_000;
/// The editor stands still while a script runs.
const LONGEST: Duration = Duration::from_secs(25);

const LANGUAGE: &str = "Build ground with a script in the language Rhai (like JavaScript: let, fn, for i in 0..5, arrays). \
It calculates with fields: a number for every place of the area. + - * / work on fields and numbers. One run is one undo step and answers with a picture. \
GIVEN: x, z (fields, metres of the map), cx, cz (middle of the area), size_x, size_z, seed; inside of fn use x(), z(), seed(). param(\"name\", default) reads params. \
FIELDS: ground() heights as they are; texture(t) share of a texture; noise(x, z, size, seed) -1..1 smooth; fbm(x, z, size, seed) with finer detail; ridged(x, z, size, seed) 0..1 with crests; \
cells(x, z, size, seed) metres to the border of cells like broken slabs; cell_value(x, z, size, seed) 0..1 for each cell; dist(px, pz) metres to a point; line([[x,z],..]) metres to a line; \
line_height([[x,z,y],..]) height of the nearest place of a line; inside([[x,z],..]) metres inside an outline, negative outside; stamp(mask, x, z, length, turn[, width]) a shape from list_masks. \
MATHS: abs min max sqrt sin cos atan2 pow exp floor hypot(a,b); clamp(f,a,b); smooth(a,b,f) 0 at a to 1 at b, also with a > b; mix(a,b,t); grow(a,b,k) the higher of two grown together over k metres; blur(f, metres); \
distance(f) metres to where f > 0.5; lowest(f) highest(f) average(f) value(f, x, z). Bend forms by giving moved places: noise(x + 20*noise(x,z,90,1), z, ..). \
FORMS OF HEIGHTS h: slope(h) degrees; hollows(h, size), ridges(h, size), streams(h, spacing), foot(h, size) 0..1. \
CHANCE: rand(n) 0..1 for a number; spots(count, apart, n) places [x, z] in the area. \
RESULT: height(h); paint(t, share) lays a texture over what is there, in the order of the calls, t is an id or a name like \"TalaMoss\"; tint(\"#rrggbb\", share) ground colour, #808080 is neutral; shade(f) -1 darker to 1 lighter; \
place(model, x, z, scale, yaw); soften_edges() at last takes straight texture edges out of the 32 m cells of the area. print(v) for looking at values. A 32 m cell holds four textures, so use few of them.";

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    vec![
        tool("run_script", LANGUAGE, json!({
            "script": s("The script; or give recipe"),
            "recipe": s("Name of a script kept with save_as, see list_recipes"),
            "params": {"type": "object", "description": "Values for param(), numbers, texts, true or lists"},
            "area": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "[min_x, min_z, max_x, max_z], up to about 1100 x 1100 m"},
            "seed": json!({"type": "integer", "description": "Another number gives another variation, default 1"}),
            "edge": n("Metres over which everything fades out towards the edge of the area, 0 to 200, default 16"),
            "step": n("Metres between the places of a field, 0.5 to 4, default 1 and more for large areas"),
            "preview": b("true only draws the picture and changes nothing"),
            "seeds": {"type": "array", "items": {"type": "integer"}, "minItems": 1, "maxItems": 6, "description": "With preview: draw these variations side by side"},
            "save_as": s("Keep the script as a recipe of this name when it ran without a mistake. Begin it with a comment // that says what it builds and its params")}),
            &["area"], false, false),
        tool("soften_edges", "Take out straight texture edges on the 32 m cells, which check_map names in look: both sides run into each other over an uneven strip. One undo step.",
            json!({"area": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4, "description": "[min_x, min_z, max_x, max_z], up to 1100 x 1100 m"}}), &["area"], false, false),
        tool("list_recipes", "Scripts kept as recipes, with their first comment. Give a name to read the whole script.", json!({"name": s("Name of a recipe")}), &[], true, false),
    ]
}

pub fn is_mine(name: &str) -> bool { matches!(name, "run_script" | "list_recipes" | "soften_edges") }

/// A number for every place of the area, or the same one everywhere.
#[derive(Clone)]
struct Field(Rc<Vec<f32>>);

enum Val { One(f32), Many(Rc<Vec<f32>>) }

impl Val {
    fn read(value: &Dynamic) -> Res<Self> {
        if let Some(field) = value.read_lock::<Field>() { return Ok(Self::Many(field.0.clone())); }
        number(value).map(Self::One)
    }
    fn at(&self, i: usize) -> f32 { match self { Self::One(v) => *v, Self::Many(m) => m[i] } }
}

fn number(value: &Dynamic) -> Res<f32> {
    value.as_float().map(|v| v as f32).or_else(|_| value.as_int().map(|v| v as f32))
        .map_err(|kind| format!("a number or field is needed, not {kind}").into())
}

/// An array of places as numbers.
fn places(list: &Array, least: usize, numbers: usize) -> Res<Vec<Vec<f32>>> {
    if list.len() < least || list.len() > 2000 { return Err(format!("a list of at least {least} places is needed").into()); }
    list.iter().map(|p| {
        let p = p.read_lock::<Array>().ok_or("a place has to be a list like [x, z]")?;
        if p.len() < numbers { return Err(format!("a place needs {numbers} numbers here").into()); }
        p.iter().map(number).collect()
    }).collect()
}

fn soft(t: f32) -> f32 { let t = t.clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }

fn hash(x: i32, z: i32, seed: i32, n: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374_761_393) ^ (z as u32).wrapping_mul(668_265_263)
        ^ (seed as u32).wrapping_mul(1_442_695_041) ^ (n as u32).wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h = (h ^ (h >> 16)).wrapping_mul(2_654_435_769);
    ((h ^ (h >> 15)) & 0xff_ffff) as f32 / 16_777_216.0
}

/// Smooth, about -1 to 1.
pub(super) fn wave(p: Vec2, seed: i32) -> f32 {
    let (cell, f) = (p.floor(), p - p.floor());
    let s = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let corner = |x: i32, z: i32| Vec2::from_angle(hash(cell.x as i32 + x, cell.y as i32 + z, seed, 1) * std::f32::consts::TAU)
        .dot(f - Vec2::new(x as f32, z as f32));
    corner(0, 0).lerp(corner(1, 0), s.x).lerp(corner(0, 1).lerp(corner(1, 1), s.x), s.y) * 1.5
}

fn fbm(p: Vec2, seed: i32) -> f32 {
    let (mut sum, mut share, mut total, mut p) = (0.0, 1.0, 0.0, p);
    for i in 0..5 { sum += share * wave(p, seed + i * 17); total += share; share *= 0.5; p *= 2.0; }
    sum / total
}

fn ridged(p: Vec2, seed: i32) -> f32 {
    let (mut sum, mut share, mut total, mut weight, mut p) = (0.0, 1.0, 0.0, 1.0f32, p);
    for i in 0..5 {
        let r = (1.0 - wave(p, seed + i * 31).abs()).powi(2);
        sum += share * r * weight;
        weight = (r * 1.4).clamp(0.0, 1.0);
        total += share; share *= 0.5; p *= 2.0;
    }
    sum / total
}

/// Voronoi: the value of the nearest cell, and how far its border is, in cells.
fn cell(p: Vec2, seed: i32) -> (f32, f32) {
    let base = p.floor().as_ivec2();
    let (mut near, mut second, mut value) = (9.0f32, 9.0f32, 0.0);
    for dz in -1..=1 { for dx in -1..=1 {
        let (x, z) = (base.x + dx, base.y + dz);
        let d = p.distance(Vec2::new(x as f32 + hash(x, z, seed, 2), z as f32 + hash(x, z, seed, 3)));
        if d < near { second = near; near = d; value = hash(x, z, seed, 4); } else { second = second.min(d); }
    } }
    (value, (second - near) / 2.0)
}

/// The nearest place of a line: its distance and how far along, as part of the points.
fn nearest(line: &[Vec2], at: Vec2) -> (f32, usize, f32) {
    if line.len() == 1 { return (at.distance(line[0]), 0, 0.0); }
    line.windows(2).enumerate().map(|(i, p)| {
        let way = p[1] - p[0];
        let t = ((at - p[0]).dot(way) / way.length_squared().max(1e-6)).clamp(0.0, 1.0);
        (at.distance(p[0] + way * t), i, t)
    }).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap()
}

enum Tint { Color([u8; 3], Rc<Vec<f32>>), Shade(Rc<Vec<f32>>) }

#[derive(Default)]
struct Out { height: Option<Rc<Vec<f32>>>, paints: Vec<(u32, Rc<Vec<f32>>)>, tints: Vec<Tint>, objects: Vec<(String, Vec2, f32, f32)>, said: Vec<String>, soften: bool }

/// The ground a script works on.
pub(super) struct Land { pub(super) low: Vec2, step: f32, pub(super) wide: usize, pub(super) high: usize, pub(super) heights: Vec<f32>, pub(super) texels: Vec<Texel>, pub(super) colors: Vec<[u8; 3]>, names: HashMap<String, u32> }

impl Land {
    fn place(&self, i: usize) -> Vec2 { self.low + Vec2::new((i % self.wide) as f32, (i / self.wide) as f32) * self.step }
    fn count(&self) -> usize { self.wide * self.high }
    fn far(&self) -> Vec2 { self.place(self.count() - 1) }

    fn sample(&self, field: &[f32], at: Vec2) -> f32 {
        let p = ((at - self.low) / self.step).clamp(Vec2::ZERO, Vec2::new((self.wide - 1) as f32, (self.high - 1) as f32));
        let (x, z) = ((p.x as usize).min(self.wide - 2), (p.y as usize).min(self.high - 2));
        let (u, v) = (p.x - x as f32, p.y - z as f32);
        let i = z * self.wide + x;
        (field[i] * (1.0 - u) + field[i + 1] * u) * (1.0 - v) + (field[i + self.wide] * (1.0 - u) + field[i + self.wide + 1] * u) * v
    }

    fn slope(&self, h: &[f32]) -> Vec<Vec2> {
        (0..self.count()).map(|i| {
            let (x, z) = (i % self.wide, i / self.wide);
            let (a, b) = (x.saturating_sub(1), (x + 1).min(self.wide - 1));
            let (c, d) = (z.saturating_sub(1), (z + 1).min(self.high - 1));
            Vec2::new((h[z * self.wide + b] - h[z * self.wide + a]) / (b - a) as f32, (h[d * self.wide + x] - h[c * self.wide + x]) / (d - c) as f32) / self.step
        }).collect()
    }

    /// Three running means are nearly a bell.
    fn blur(&self, field: &[f32], metres: f32) -> Vec<f32> {
        let reach = (metres / self.step * 0.6).round() as usize;
        let mut now = field.to_vec();
        if reach == 0 { return now; }
        let mean = |line: &[f32]| -> Vec<f32> {
            let mut sums = Vec::with_capacity(line.len() + 1);
            sums.push(0.0f64);
            for v in line { sums.push(sums.last().unwrap() + f64::from(*v)); }
            (0..line.len()).map(|i| {
                let (a, b) = (i.saturating_sub(reach), (i + reach + 1).min(line.len()));
                ((sums[b] - sums[a]) / (b - a) as f64) as f32
            }).collect()
        };
        for _ in 0..3 {
            for row in now.chunks_mut(self.wide) { let m = mean(row); row.copy_from_slice(&m); }
            for x in 0..self.wide {
                let column: Vec<f32> = (0..self.high).map(|z| now[z * self.wide + x]).collect();
                for (z, v) in mean(&column).into_iter().enumerate() { now[z * self.wide + x] = v; }
            }
        }
        now
    }

    /// Metres to the nearest place where the field is over a half.
    fn distance(&self, field: &[f32]) -> Vec<f32> {
        let mut near: Vec<Option<(i32, i32)>> = (0..self.count()).map(|i| (field[i] > 0.5).then_some(((i % self.wide) as i32, (i / self.wide) as i32))).collect();
        let (wide, high) = (self.wide as i32, self.high as i32);
        let far = |a: Option<(i32, i32)>, x: i32, z: i32| a.map_or(i64::MAX, |(u, v)| i64::from(u - x).pow(2) + i64::from(v - z).pow(2));
        for back in [false, true] {
            for n in 0..self.count() {
                let i = if back { self.count() - 1 - n } else { n };
                let (x, z) = ((i % self.wide) as i32, (i / self.wide) as i32);
                let s = if back { -1 } else { 1 };
                for (dx, dz) in [(-s, 0), (-s, -s), (0, -s), (s, -s)] {
                    let (u, v) = (x + dx, z + dz);
                    if u < 0 || v < 0 || u >= wide || v >= high { continue; }
                    let other = near[(v * wide + u) as usize];
                    if far(other, x, z) < far(near[i], x, z) { near[i] = other; }
                }
            }
        }
        (0..self.count()).map(|i| match far(near[i], (i % self.wide) as i32, (i / self.wide) as i32) { i64::MAX => 1e6, d => (d as f32).sqrt() * self.step }).collect()
    }

    /// A form of the ground, found on its 2 m grid.
    fn form(&self, kind: &str, h: &[f32], size: f32) -> Result<Vec<f32>, String> {
        let range = (area_ops::key(self.low), area_ops::key(self.far()));
        let heights: Heights = (range.0.1..=range.1.1).flat_map(|z| (range.0.0..=range.1.0).map(move |x| (x, z)))
            .map(|k| (k, self.sample(h, area_ops::world(k)))).collect();
        let found = form::find(kind, &heights, range, size, None)?;
        Ok((0..self.count()).map(|i| found.at(self.place(i))).collect())
    }

    fn texture(&self, value: &Dynamic) -> Res<u32> {
        if let Ok(id) = value.as_int() { return u32::try_from(id).map_err(|_| "a texture is an id or a name".into()); }
        let name = value.clone().into_string().map_err(|_| "a texture is an id or a name")?;
        self.names.get(&name.to_lowercase()).copied().ok_or_else(|| format!("there is no texture {name}, see list_textures").into())
    }
}

fn engine(land: &Rc<Land>, out: &Rc<RefCell<Out>>, params: &Value, seed: i32) -> Engine {
    let mut engine = Engine::new();
    let until = Instant::now() + LONGEST;
    engine.set_max_operations(5_000_000).set_max_expr_depths(128, 64).set_max_array_size(100_000).set_max_string_size(100_000).set_max_modules(0);
    engine.on_progress(move |_| (Instant::now() > until).then(|| Dynamic::from("it took too long")));
    engine.register_type_with_name::<Field>("field");
    {
        let out = out.clone();
        engine.on_print(move |said| { let mut out = out.borrow_mut(); if out.said.len() < 40 { out.said.push(said.chars().take(300).collect()); } });
    }
    let field = |values: Vec<f32>| Field(Rc::new(values));
    /// One value for each place, or a number where only numbers were given.
    fn each(land: &Land, args: &[Dynamic], f: impl Fn(&[f32]) -> f32) -> Res<Dynamic> {
        let args: Vec<Val> = args.iter().map(Val::read).collect::<Res<_>>()?;
        if args.iter().all(|a| matches!(a, Val::One(_))) {
            return Ok(Dynamic::from_float(f(&args.iter().map(|a| a.at(0)).collect::<Vec<_>>()) as FLOAT));
        }
        let mut now = vec![0.0; args.len()];
        Ok(Dynamic::from(Field(Rc::new((0..land.count()).map(|i| {
            for (v, a) in now.iter_mut().zip(&args) { *v = a.at(i); }
            f(&now)
        }).collect()))))
    }
    macro_rules! operator { ($name:literal, $f:expr) => {{
        let f: fn(f32, f32) -> f32 = $f;
        engine.register_fn($name, move |a: Field, b: Field| Field(Rc::new(a.0.iter().zip(b.0.iter()).map(|(a, b)| f(*a, *b)).collect())));
        engine.register_fn($name, move |a: Field, b: FLOAT| Field(Rc::new(a.0.iter().map(|a| f(*a, b as f32)).collect())));
        engine.register_fn($name, move |a: Field, b: INT| Field(Rc::new(a.0.iter().map(|a| f(*a, b as f32)).collect())));
        engine.register_fn($name, move |a: FLOAT, b: Field| Field(Rc::new(b.0.iter().map(|b| f(a as f32, *b)).collect())));
        engine.register_fn($name, move |a: INT, b: Field| Field(Rc::new(b.0.iter().map(|b| f(a as f32, *b)).collect())));
    }} }
    operator!("+", |a, b| a + b);
    operator!("-", |a, b| a - b);
    operator!("*", |a, b| a * b);
    operator!("/", |a, b| if b.abs() < 1e-9 { 0.0 } else { a / b });
    engine.register_fn("-", |a: Field| Field(Rc::new(a.0.iter().map(|v| -v).collect())));
    macro_rules! maths {
        ($name:literal, 1, $f:expr) => {{ let land = land.clone(); engine.register_fn($name, move |a: Dynamic| each(&land, &[a], $f)); }};
        ($name:literal, 2, $f:expr) => {{ let land = land.clone(); engine.register_fn($name, move |a: Dynamic, b: Dynamic| each(&land, &[a, b], $f)); }};
        ($name:literal, 3, $f:expr) => {{ let land = land.clone(); engine.register_fn($name, move |a: Dynamic, b: Dynamic, c: Dynamic| each(&land, &[a, b, c], $f)); }};
        ($name:literal, 4, $f:expr) => {{ let land = land.clone(); engine.register_fn($name, move |a: Dynamic, b: Dynamic, c: Dynamic, d: Dynamic| each(&land, &[a, b, c, d], $f)); }};
    }
    maths!("abs", 1, |v: &[f32]| v[0].abs());
    maths!("sqrt", 1, |v: &[f32]| v[0].max(0.0).sqrt());
    maths!("sin", 1, |v: &[f32]| v[0].sin());
    maths!("cos", 1, |v: &[f32]| v[0].cos());
    maths!("exp", 1, |v: &[f32]| v[0].min(60.0).exp());
    maths!("floor", 1, |v: &[f32]| v[0].floor());
    maths!("min", 2, |v: &[f32]| v[0].min(v[1]));
    maths!("max", 2, |v: &[f32]| v[0].max(v[1]));
    maths!("pow", 2, |v: &[f32]| v[0].max(0.0).powf(v[1]));
    maths!("hypot", 2, |v: &[f32]| v[0].hypot(v[1]));
    maths!("atan2", 2, |v: &[f32]| v[0].atan2(v[1]));
    maths!("clamp", 3, |v: &[f32]| v[0].max(v[1]).min(v[2]));
    maths!("mix", 3, |v: &[f32]| v[0] + (v[1] - v[0]) * v[2]);
    maths!("smooth", 3, |v: &[f32]| { let wide = v[1] - v[0]; soft((v[2] - v[0]) / if wide.abs() < 1e-6 { 1e-6 } else { wide }) });
    maths!("grow", 3, |v: &[f32]| v[0].max(v[1]) + (v[2] - (v[0] - v[1]).abs()).max(0.0).powi(2) / (4.0 * v[2].max(1e-3)));
    maths!("noise", 4, |v: &[f32]| wave(Vec2::new(v[0], v[1]) / v[2].max(0.5), v[3] as i32));
    maths!("fbm", 4, |v: &[f32]| fbm(Vec2::new(v[0], v[1]) / v[2].max(0.5), v[3] as i32));
    maths!("ridged", 4, |v: &[f32]| ridged(Vec2::new(v[0], v[1]) / v[2].max(0.5), v[3] as i32));
    maths!("cells", 4, |v: &[f32]| cell(Vec2::new(v[0], v[1]) / v[2].max(0.5), v[3] as i32).1 * v[2].max(0.5));
    maths!("cell_value", 4, |v: &[f32]| cell(Vec2::new(v[0], v[1]) / v[2].max(0.5), v[3] as i32).0);

    let all = |f: &dyn Fn(Vec2) -> f32| field((0..land.count()).map(|i| f(land.place(i))).collect());
    let (xs, zs, hs) = (all(&|p| p.x), all(&|p| p.y), field(land.heights.clone()));
    engine.register_fn("x", move || xs.clone());
    engine.register_fn("z", move || zs.clone());
    engine.register_fn("ground", move || hs.clone());
    engine.register_fn("seed", move || INT::from(seed));
    engine.register_fn("rand", |n: INT| FLOAT::from(hash(n as i32, 7, 11, 5)));
    let given = params.clone();
    engine.register_fn("param", move |name: &str, default: Dynamic| -> Res<Dynamic> {
        let Some(value) = given.get(name).filter(|v| !v.is_null()) else { return Ok(default) };
        // A whole number counts as one with a fraction where the default is one.
        if default.is_float() && let Some(v) = value.as_f64() { return Ok(Dynamic::from_float(v)); }
        dynamic(value)
    });
    macro_rules! with_land { ($name:literal, |$land:ident $(, $arg:ident : $kind:ty)*| $body:expr) => {{
        let $land = land.clone();
        engine.register_fn($name, move |$($arg: $kind),*| -> Res<_> { $body });
    }} }
    with_land!("texture", |land, t: Dynamic| {
        let id = land.texture(&t)?;
        Ok(Field(Rc::new(land.texels.iter().map(|t| t.iter().filter(|t| t.0 == id).map(|t| t.1).sum()).collect())))
    });
    with_land!("dist", |land, px: Dynamic, pz: Dynamic| {
        let p = Vec2::new(number(&px)?, number(&pz)?);
        Ok(Field(Rc::new((0..land.count()).map(|i| land.place(i).distance(p)).collect())))
    });
    with_land!("line", |land, points: Array| {
        let line: Vec<Vec2> = places(&points, 1, 2)?.iter().map(|p| Vec2::new(p[0], p[1])).collect();
        Ok(Field(Rc::new((0..land.count()).map(|i| nearest(&line, land.place(i)).0).collect())))
    });
    with_land!("line_height", |land, points: Array| {
        let points = places(&points, 1, 3)?;
        let line: Vec<Vec2> = points.iter().map(|p| Vec2::new(p[0], p[1])).collect();
        Ok(Field(Rc::new((0..land.count()).map(|i| {
            let (_, n, t) = nearest(&line, land.place(i));
            points[n][2].lerp(points[(n + 1).min(points.len() - 1)][2], t)
        }).collect())))
    });
    with_land!("inside", |land, points: Array| {
        let mut line: Vec<Vec2> = places(&points, 3, 2)?.iter().map(|p| Vec2::new(p[0], p[1])).collect();
        line.push(line[0]);
        Ok(Field(Rc::new((0..land.count()).map(|i| {
            let at = land.place(i);
            let crossings = line.windows(2).filter(|p| (p[0].y > at.y) != (p[1].y > at.y)
                && at.x < (p[1].x - p[0].x) * (at.y - p[0].y) / (p[1].y - p[0].y) + p[0].x).count();
            nearest(&line, at).0 * if crossings % 2 == 1 { 1.0 } else { -1.0 }
        }).collect())))
    });
    let stamped = |land: &Land, mask: &str, place: &[Dynamic]| -> Res<Field> {
        let place = place.iter().map(number).collect::<Res<Vec<f32>>>()?;
        let stamps = masks::Stamps::read(&json!({"mask": mask, "stamps": [place]}))?;
        Ok(Field(Rc::new((0..land.count()).map(|i| stamps.share(land.place(i))).collect())))
    };
    with_land!("stamp", |land, mask: &str, px: Dynamic, pz: Dynamic, length: Dynamic, turn: Dynamic| stamped(&land, mask, &[px, pz, length, turn]));
    with_land!("stamp", |land, mask: &str, px: Dynamic, pz: Dynamic, length: Dynamic, turn: Dynamic, width: Dynamic| stamped(&land, mask, &[px, pz, length, turn, width]));
    with_land!("blur", |land, f: Field, metres: Dynamic| Ok(Field(Rc::new(land.blur(&f.0, number(&metres)?)))));
    with_land!("distance", |land, f: Field| Ok(Field(Rc::new(land.distance(&f.0)))));
    with_land!("slope", |land, h: Field| Ok(Field(Rc::new(land.slope(&h.0).into_iter().map(|s| s.length().atan().to_degrees()).collect()))));
    for kind in ["hollows", "ridges", "streams", "foot"] {
        let land = land.clone();
        engine.register_fn(kind, move |h: Field, size: Dynamic| -> Res<Field> {
            Ok(Field(Rc::new(land.form(kind, &h.0, number(&size)?.clamp(4.0, 200.0))?)))
        });
    }
    with_land!("value", |land, f: Field, px: Dynamic, pz: Dynamic| Ok(FLOAT::from(land.sample(&f.0, Vec2::new(number(&px)?, number(&pz)?)))));
    engine.register_fn("lowest", |f: Field| FLOAT::from(f.0.iter().copied().fold(f32::MAX, f32::min)));
    engine.register_fn("highest", |f: Field| FLOAT::from(f.0.iter().copied().fold(f32::MIN, f32::max)));
    engine.register_fn("average", |f: Field| f.0.iter().map(|&v| FLOAT::from(v)).sum::<FLOAT>() / f.0.len() as FLOAT);
    with_land!("spots", |land, count: INT, apart: Dynamic, n: INT| {
        let (apart, wide) = (number(&apart)?, land.far() - land.low);
        let mut found: Vec<Vec2> = Vec::new();
        for i in 0..(count.clamp(0, 2000) as i32 * 30) {
            if found.len() as INT >= count { break; }
            let at = land.low + wide * Vec2::new(hash(i, 1, n as i32, 6), hash(i, 2, n as i32, 6));
            if found.iter().all(|f| f.distance(at) >= apart) { found.push(at); }
        }
        Ok(found.into_iter().map(|p| Dynamic::from_array(vec![Dynamic::from_float(p.x.into()), Dynamic::from_float(p.y.into())])).collect::<Array>())
    });

    // What the script wants.
    fn whole(land: &Land, value: &Dynamic) -> Res<Rc<Vec<f32>>> {
        let field = match Val::read(value)? { Val::Many(field) => field, Val::One(v) => Rc::new(vec![v; land.count()]) };
        if field.iter().any(|v| !v.is_finite()) { return Err("the field holds values that are no number".into()); }
        Ok(field)
    }
    macro_rules! wish { ($name:literal, |$land:ident, $out:ident $(, $arg:ident : $kind:ty)*| $body:expr) => {{
        let ($land, $out) = (land.clone(), out.clone());
        engine.register_fn($name, move |$($arg: $kind),*| -> Res<()> { let mut $out = $out.borrow_mut(); $body; Ok(()) });
    }} }
    wish!("height", |land, out, h: Dynamic| out.height = Some(whole(&land, &h)?));
    wish!("paint", |land, out, t: Dynamic, share: Dynamic| {
        if out.paints.len() >= 24 { return Err("at most 24 calls of paint".into()); }
        let wish = (land.texture(&t)?, whole(&land, &share)?);
        out.paints.push(wish);
    });
    wish!("tint", |land, out, color: &str, share: Dynamic| {
        let color = super::paint::hex(color).ok_or("a colour looks like #7f8a90")?;
        let share = whole(&land, &share)?;
        out.tints.push(Tint::Color(color, share));
    });
    wish!("shade", |land, out, f: Dynamic| { let f = whole(&land, &f)?; out.tints.push(Tint::Shade(f)); });
    wish!("place", |_land, out, model: &str, px: Dynamic, pz: Dynamic, scale: Dynamic, yaw: Dynamic| {
        if out.objects.len() >= 500 { return Err("at most 500 objects".into()); }
        let object = (model.to_owned(), Vec2::new(number(&px)?, number(&pz)?), number(&scale)?.clamp(0.05, 100.0), number(&yaw)?);
        out.objects.push(object);
    });
    wish!("soften_edges", |_land, out| out.soften = true);
    engine
}

fn dynamic(value: &Value) -> Res<Dynamic> {
    Ok(match value {
        Value::Bool(v) => (*v).into(),
        Value::Number(v) => v.as_i64().map_or_else(|| Dynamic::from_float(v.as_f64().unwrap_or(0.0)), Dynamic::from_int),
        Value::String(v) => v.clone().into(),
        Value::Array(v) => Dynamic::from_array(v.iter().map(dynamic).collect::<Res<_>>()?),
        _ => return Err("params hold numbers, texts, true or lists".into()),
    })
}

fn run(land: &Rc<Land>, script: &str, params: &Value, seed: i32) -> Result<Out, String> {
    let out = Rc::new(RefCell::new(Out::default()));
    let engine = engine(land, &out, params, seed);
    let mut scope = Scope::new();
    let (middle, size) = ((land.low + land.far()) / 2.0, land.far() - land.low);
    for (name, value) in [("cx", middle.x), ("cz", middle.y), ("size_x", size.x), ("size_z", size.y)] { scope.push_constant(name, FLOAT::from(value)); }
    scope.push_constant("seed", INT::from(seed));
    for name in ["x", "z"] { let all = engine.eval::<Field>(&format!("{name}()")).map_err(|e| e.to_string())?; scope.push(name, all); }
    engine.run_with_scope(&mut scope, script).map_err(|e| format!("The script stopped: {e}"))?;
    drop((engine, scope));
    let mut out = Rc::try_unwrap(out).map_err(|_| "The script did not end")?.into_inner();
    out.said.retain(|s| !s.is_empty());
    Ok(out)
}

/// What a script wants, faded out towards the edge of the area.
struct Plan<'a> { land: &'a Land, out: Out, edge: Vec<f32> }

impl<'a> Plan<'a> {
    fn new(land: &'a Land, out: Out, edge: f32) -> Self {
        let (low, high) = (land.low, land.far());
        let edge = (0..land.count()).map(|i| {
            let at = land.place(i);
            let left = (at - low).min(high - at).min_element();
            // It wanders, or a straight line would show.
            if edge <= 0.0 { 1.0 } else { soft((left - (wave(at / 23.0, 9) + 1.0) * edge * 0.2) / (edge * 0.6)) }
        }).collect();
        Self { land, out, edge }
    }

    fn heights(&self) -> Vec<f32> {
        match &self.out.height {
            Some(new) => (0..self.land.count()).map(|i| self.land.heights[i] + (new[i] - self.land.heights[i]) * self.edge[i]).collect(),
            None => self.land.heights.clone(),
        }
    }

    /// The new textures of a place and how much of the old ground they cover. Later ones lie above.
    fn mix(&self, read: &dyn Fn(&[f32]) -> f32) -> Option<(Texel, f32)> {
        let edge = read(&self.edge);
        if edge <= 0.0 { return None; }
        let mut found: Vec<(u32, f32)> = Vec::with_capacity(6);
        let mut old = 1.0;
        for (id, share) in &self.out.paints {
            let share = read(share).clamp(0.0, 1.0) * edge;
            if share <= 0.0 { continue; }
            for f in &mut found { f.1 *= 1.0 - share; }
            old *= 1.0 - share;
            match found.iter_mut().find(|f| f.0 == *id) { Some(f) => f.1 += share, None => found.push((*id, share)) }
        }
        let blend = 1.0 - old;
        if blend < 0.004 { return None; }
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        found.truncate(4);
        let sum: f32 = found.iter().map(|f| f.1).sum();
        Some((std::array::from_fn(|i| found.get(i).map_or((0, 0.0), |f| (f.0, f.1 / sum))), blend))
    }

    fn color(&self, now: [u8; 3], read: &dyn Fn(&[f32]) -> f32) -> [u8; 3] {
        let edge = read(&self.edge);
        let mut c = now.map(f32::from);
        for tint in &self.out.tints {
            match tint {
                Tint::Color(to, share) => { let share = read(share).clamp(0.0, 1.0) * edge; for n in 0..3 { c[n] += (f32::from(to[n]) - c[n]) * share; } }
                Tint::Shade(by) => { let by = 1.0 + read(by).clamp(-0.9, 1.0) * edge; for v in &mut c { *v = (*v * by).min(255.0); } }
            }
        }
        c.map(|v| v.round().clamp(0.0, 255.0) as u8)
    }

    /// The area from above in its colours, lit from the north-west.
    fn picture(&self, colors: &HashMap<u32, Vec3>, most: u32) -> image::RgbImage {
        let land = self.land;
        let heights = self.heights();
        let slopes = land.slope(&heights);
        let skip = land.wide.max(land.high).div_ceil(most as usize).max(1);
        let light = Vec3::new(-0.55, 0.65, -0.5).normalize();
        image::RgbImage::from_fn((land.wide / skip) as u32, (land.high / skip) as u32, |x, z| {
            let i = z as usize * skip * land.wide + x as usize * skip;
            let read = |f: &[f32]| f[i];
            let (new, blend) = self.mix(&read).unwrap_or(([(0, 0.0); 4], 0.0));
            let mut c = Vec3::ZERO;
            for (list, part) in [(land.texels[i], 1.0 - blend), (new, blend)] {
                for (id, share) in list { c += colors.get(&id).copied().unwrap_or(Vec3::splat(90.0)) * share * part; }
            }
            let tint = Vec3::from_array(self.color(land.colors[i], &read).map(f32::from)) / 128.0;
            let lit = Vec3::new(-slopes[i].x, 1.0, -slopes[i].y).normalize().dot(light).max(0.0);
            // Brighter than in the editor: this is for judging the form.
            image::Rgb((c * tint * (0.45 + 1.5 * lit)).to_array().map(|v| (255.0 * (1.0 - (-v / 130.0).exp())) as u8))
        })
    }
}

fn own_folder() -> Option<PathBuf> { crate::chunk_file::folder().and_then(|f| Some(f.parent()?.join("recipes"))) }

fn folders() -> Vec<PathBuf> {
    let with_editor = std::env::current_exe().ok().and_then(|e| e.ancestors().map(|f| f.join("assets").join("recipes")).find(|f| f.is_dir()));
    own_folder().into_iter().chain(with_editor).collect()
}

fn safe(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 60 || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' ')) {
        return Err("A recipe has a name of letters, digits, _ and -".into());
    }
    Ok(name.to_owned())
}

fn recipe(name: &str) -> Result<String, String> {
    let file = format!("{}.rhai", safe(name)?);
    let path = folders().into_iter().map(|f| f.join(&file)).find(|p| p.is_file()).ok_or_else(|| format!("There is no recipe {name}, see list_recipes"))?;
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

fn about(script: &str) -> String {
    script.lines().map(str::trim).take_while(|l| l.starts_with("//")).map(|l| l.trim_start_matches('/').trim()).collect::<Vec<_>>().join(" ")
}

fn recipes() -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for path in folders().iter().filter_map(|f| std::fs::read_dir(f).ok()).flatten().flatten().map(|e| e.path()) {
        if path.extension().is_none_or(|e| e != "rhai") { continue; }
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if found.iter().any(|f| f.0 == name) { continue; }
        found.push((name, about(&std::fs::read_to_string(&path).unwrap_or_default())));
    }
    found.sort();
    found
}

fn keep(folder: &Path, name: &str, script: &str) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let path = folder.join(format!("{}.rhai", safe(name)?));
    // An older version stays beside it.
    if path.is_file() { std::fs::copy(&path, path.with_extension("rhai.old")).map_err(|e| e.to_string())?; }
    std::fs::write(path, script).map_err(|e| e.to_string())
}

impl World<'_, '_, '_, '_, '_> {
    /// The ground of the area as fields.
    pub(super) fn land(&mut self, args: &Value) -> Result<Land, String> {
        let corners: Vec<f32> = args["area"].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).collect();
        let &[ax, az, bx, bz] = corners.as_slice() else { return Err("area has to be [min_x, min_z, max_x, max_z]".into()) };
        let low = (Vec2::new(ax, az) / 2.0).round() * 2.0;
        let size = (Vec2::new(bx, bz) / 2.0).round() * 2.0 - low;
        if !(size.min_element() >= 16.0 && size.max_element() <= 2400.0) { return Err("The area has to be 16 to 2400 m wide".into()); }
        let fits = |step: f32| (size.x / step + 1.0) * (size.y / step + 1.0) <= MOST as f32;
        let step = [0.5f32, 1.0, 2.0, 4.0].into_iter().find(|s| *s >= 1.0 && fits(*s)).ok_or("The area is too large for one script")?;
        let wished = within(args, "step", step, 0.5, 4.0)?;
        let step = [0.5f32, 1.0, 2.0, 4.0].into_iter().find(|s| *s >= wished && fits(*s)).unwrap_or(step);
        let (wide, high) = ((size.x / step) as usize + 1, (size.y / step) as usize + 1);
        let range = (low, low + size);
        if !self.start(range)?.is_empty() { return Err("Part of the area is not loaded or outside of the map; use set_camera with a larger load_radius, or a smaller area".into()); }
        self.paint.ensure_library(self.client);
        let points = crate::area_tool::gather((area_ops::key(low), area_ops::key(low + size)), self.edit, self.paint, self.streaming);
        let mut names = HashMap::new();
        for layer in &self.paint.library {
            let stem = layer.color_map.rsplit(['/', '\\']).next().unwrap_or_default().to_lowercase();
            let stem = stem.rsplit_once('.').map_or(stem.as_str(), |s| s.0);
            names.entry(stem.trim_end_matches("_albedo").to_owned()).or_insert(layer.id);
        }
        let mut land = Land { low, step, wide, high, heights: Vec::new(), texels: vec![[(0, 0.0); 4]; wide * high], colors: vec![[128; 3]; wide * high], names };
        let get = |k: Key| points.get(&k).copied().unwrap_or(f32::NAN);
        land.heights = (0..land.count()).map(|i| {
            let p = land.place(i) / 2.0;
            let (k, part) = (p.floor(), p - p.floor());
            let (x, z) = (k.x as i32, k.y as i32);
            let row = |z: i32| if part.x > 0.0 { get((x, z)).lerp(get((x + 1, z)), part.x) } else { get((x, z)) };
            if part.y > 0.0 { row(z).lerp(row(z + 1), part.y) } else { row(z) }
        }).collect();
        if land.heights.iter().any(|h| h.is_nan()) { return Err("Part of the area has no ground".into()); }
        let (texels, colors) = (&mut land.texels, &mut land.colors);
        self.streaming.for_tiles(range, self.edit, self.paint, &mut |edit, paint| {
            let from = ((edit.origin - 256.0 - low) / step).ceil().max(Vec2::ZERO);
            let to = ((edit.origin + 256.0 - low) / step).floor().min(Vec2::new((wide - 1) as f32, (high - 1) as f32));
            for z in from.y as i32..=to.y as i32 { for x in from.x as i32..=to.x as i32 {
                let at = (low + Vec2::new(x as f32, z as f32) * step).min(edit.origin + 255.75);
                let i = z as usize * wide + x as usize;
                if let Some(texel) = paint.texel_at(at) { texels[i] = texel; }
                if let Some(color) = paint.color_at(at) { colors[i] = color; }
            } }
            (false, false)
        });
        Ok(land)
    }

    pub(super) fn script_call(&mut self, name: &str, args: &Value) -> Done {
        if name == "list_recipes" {
            return Ok((text(match args["name"].as_str() {
                Some(name) => json!({"name": name, "script": recipe(name)?}),
                None => json!({"recipes": recipes().iter().map(|r| json!({"name": r.0, "about": r.1})).collect::<Vec<_>>()}),
            }), None));
        }
        if name == "soften_edges" {
            let area: Vec<f32> = args["area"].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).collect();
            let &[ax, az, bx, bz] = area.as_slice() else { return Err("area has to be [min_x, min_z, max_x, max_z]".into()) };
            let (low, high) = (Vec2::new(ax, az), Vec2::new(bx, bz));
            if !((high - low).min_element() >= 32.0 && (high - low).max_element() <= 1100.0) { return Err("The area has to be 32 to 1100 m wide".into()); }
            let (before, left) = self.soften(low, high)?;
            return Ok((text(json!({"edges_before": before, "edges_left": left})), (before > 0).then_some("AI: soften edges")));
        }
        let given = |name: &str| args[name].as_str().filter(|s| !s.trim().is_empty());
        let script = match (given("script"), given("recipe")) {
            (Some(script), None) => script.to_owned(),
            (None, Some(name)) => recipe(name)?,
            _ => return Err("Give either script or recipe".into()),
        };
        if script.len() > 100_000 { return Err("The script is too long".into()); }
        let save_as = given("save_as").map(safe).transpose()?;
        let edge = within(args, "edge", 16.0, 0.0, 200.0)?;
        let preview = args["preview"] == true;
        let seed = args["seed"].as_i64().unwrap_or(1) as i32;
        let seeds: Vec<i32> = match args["seeds"].as_array() {
            Some(list) if preview => list.iter().take(6).filter_map(Value::as_i64).map(|s| s as i32).collect(),
            Some(_) => return Err("seeds is for preview; give one seed to build".into()),
            None => vec![seed],
        };
        if seeds.is_empty() { return Err("seeds has to be a list of whole numbers".into()); }
        let land = Rc::new(self.land(args)?);
        let plans = seeds.iter().map(|&s| run(&land, &script, &args["params"], s).map(|out| Plan::new(&land, out, edge))).collect::<Result<Vec<_>, _>>()?;

        let mut used: Vec<u32> = plans.iter().flat_map(|p| p.out.paints.iter().map(|t| t.0)).collect();
        used.sort_unstable();
        used.dedup();
        self.known(&used)?;
        used.extend(land.texels.iter().flatten().map(|t| t.0));
        used.sort_unstable();
        used.dedup();
        let colors: HashMap<u32, Vec3> = used.iter().filter_map(|&id| Some((id, self.texture_color(id)?))).collect();
        let across = plans.len().min(3) as u32;
        let pictures: Vec<_> = plans.iter().map(|p| p.picture(&colors, [900, 560, 400][across as usize - 1])).collect();
        let (wide, high) = pictures[0].dimensions();
        let mut sheet = image::RgbImage::new(across * (wide + 6) - 6, (plans.len() as u32).div_ceil(across) * (high + 6) - 6);
        for (n, picture) in pictures.iter().enumerate() {
            image::imageops::replace(&mut sheet, picture, i64::from(n as u32 % across * (wide + 6)), i64::from(n as u32 / across * (high + 6)));
        }

        let tenth = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
        let about: Vec<Value> = plans.iter().zip(&seeds).map(|(plan, seed)| {
            let new = plan.heights();
            let (up, down) = new.iter().zip(&land.heights).fold((0.0f32, 0.0f32), |(u, d), (n, o)| (u.max(n - o), d.max(o - n)));
            let steep = land.slope(&new).into_iter().map(|s| s.length()).fold(0.0, f32::max).atan().to_degrees();
            json!({"seed": seed, "most_raised": tenth(up), "most_lowered": tenth(down), "steepest_degrees": steep.round(), "objects": plan.out.objects.len(), "printed": plan.out.said})
        }).collect();

        let mut placed = 0;
        let mut kept_old = false;
        let mut softened = None;
        if !preview {
            let plan = plans.into_iter().next().unwrap();
            let objects = self.may_all_be_placed(&plan.out.objects)?;
            let range = (land.low, land.far());
            let mut changed = false;
            if plan.out.height.is_some() {
                if let Some(reason) = self.edit.blocked() { return Err(reason.into()); }
                let heights = plan.heights();
                let new: Heights = (area_ops::key(range.0).1..=area_ops::key(range.1).1).flat_map(|z| (area_ops::key(range.0).0..=area_ops::key(range.1).0).map(move |x| (x, z)))
                    .filter_map(|k| {
                        let at = area_ops::world(k);
                        let (new, old) = (land.sample(&heights, at), land.sample(&land.heights, at));
                        ((new - old).abs() > 1e-3).then_some((k, new))
                    }).collect();
                if !new.is_empty() { changed |= crate::area_tool::write_heights(&new, self.edit, self.paint, self.streaming); self.finish(); }
            }
            if !plan.out.paints.is_empty() {
                let source = |at: Vec2| plan.mix(&|f| land.sample(f, at));
                let room = Room::plan(range, self.edit, self.paint, self.streaming, &source, &crate::room::weigh_old_first);
                changed |= self.painted(range, &mut |paint| paint.write_texels(range, &|at| source(at).map(|m| room.fit(at, m))));
            }
            if plan.out.soften {
                // Form and textures are written by now, so a failure here is only told.
                match self.soften(range.0, range.1) {
                    Ok((before, left)) => { softened = Some(json!([before, left])); changed |= before > left; }
                    Err(reason) => softened = Some(json!(format!("not looked for: {reason}"))),
                }
            }
            if !plan.out.tints.is_empty() {
                changed |= self.painted(range, &mut |paint| {
                    if !paint.colors_ready() { kept_old = true; return false; }
                    paint.color_where(range, &|at, now| {
                        let new = plan.color(now, &|f| land.sample(f, at));
                        (new, if new == now { 0.0 } else { 1.0 })
                    })
                });
            }
            if !objects.is_empty() {
                let poses: Vec<(String, Pose)> = objects.into_iter().filter_map(|(model, at, scale, yaw)| Some((model, Pose {
                    position: Vec3::new(at.x, self.ground(at)?, at.y), rotation: Quat::from_rotation_y(yaw.to_radians()), scale }))).collect();
                let tints = vec![crate::prop_edit::NEUTRAL_TINT; poses.len()];
                placed = poses.len();
                self.with_props(|world, props, entities| world.props.place_tinted(props, &poses, &tints, entities));
                changed = true;
            }
            if !changed { return Err("The script changed nothing. It has to call height, paint, tint, shade or place.".into()); }
        }
        if let Some(name) = &save_as { keep(&own_folder().ok_or("No settings folder")?, name, &script)?; }
        let mut answer = super::png(&sheet)?;
        answer.push(json!({"type": "text", "text": json!({"changed_the_map": !preview, "in_a_row": across, "runs": about, "placed": placed,
            "without_ground_colour": kept_old, "straight_edges_before_and_after": softened, "metres_per_place": land.step, "saved_as": save_as}).to_string()}));
        Ok((Ok(answer), (!preview).then_some("AI: script")))
    }

    fn may_all_be_placed(&self, objects: &[(String, Vec2, f32, f32)]) -> Result<Vec<(String, Vec2, f32, f32)>, String> {
        if objects.is_empty() { return Ok(Vec::new()); }
        let index = self.client.index.as_ref().ok_or("The client files are not ready")?;
        if let Some(wrong) = objects.iter().find(|o| !self.may_place(index, &o.0)) { return Err(format!("No model {:?}, see find_models", wrong.0)); }
        Ok(objects.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn land(side: usize) -> Rc<Land> {
        Rc::new(Land { low: Vec2::splat(-(side as f32) / 2.0), step: 1.0, wide: side + 1, high: side + 1, heights: vec![10.0; (side + 1) * (side + 1)],
            texels: vec![[(5, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)]; (side + 1) * (side + 1)], colors: vec![[128; 3]; (side + 1) * (side + 1)],
            names: [("moss".to_owned(), 7), ("dirt".to_owned(), 8)].into() })
    }

    #[test]
    fn a_script_builds_a_hill_with_soil_on_its_slopes() {
        let land = land(100);
        let out = run(&land, r#"
            // a hill
            fn dome(r, h) { smooth(r, 0, hypot(x(), z())) * h }
            let up = dome(param("wide", 40.0), 12);
            let h = ground() + up;
            height(h);
            paint("moss", smooth(0.5, 3, up));
            paint(8, smooth(15, 25, slope(h)));
            shade(-0.3 * hollows(h, 12));
            print(highest(h));
        "#, &json!({"wide": 30}), 1).unwrap();
        let plan = Plan::new(&land, out, 10.0);
        let h = plan.heights();
        assert!((land.sample(&h, Vec2::ZERO) - 22.0).abs() < 0.05, "{}", land.sample(&h, Vec2::ZERO));
        assert_eq!((land.sample(&h, Vec2::new(35.0, 0.0)), h[0]), (10.0, 10.0));
        let at = |x: f32| plan.mix(&|f| land.sample(f, Vec2::new(x, 0.0)));
        assert_eq!(at(0.0).unwrap().0[0], (7, 1.0), "moss on top");
        assert_eq!(at(15.0).unwrap().0[0].0, 8, "dirt where it is steep");
        assert!(at(40.0).is_none());
        assert!(plan.out.said[0].starts_with("22"), "{:?}", plan.out.said);
        assert_eq!(plan.picture(&HashMap::new(), 50).width(), 33);
    }

    #[test]
    fn fields_know_lines_outlines_and_distances() {
        let land = land(60);
        let run = |script: &str| run(&land, script, &Value::Null, 3).map(|o| o.said.join(" "));
        let said = run(r#"
            print(value(line([[-20, 0], [20, 0]]), 5, 8) == 8.0);
            print(value(inside([[-10, -10], [10, -10], [10, 10], [-10, 10]]), 0, 4) == 6.0);
            print(value(inside([[-10, -10], [10, -10], [10, 10], [-10, 10]]), 14, 0) == -4.0);
            print(value(line_height([[-20, 0, 2], [20, 0, 6]]), 0, 9) == 4.0);
            print(value(distance(smooth(6, 5, dist(0, 0))), 20, 0) > 13.0);
            print(value(blur(dist(0, 0), 6), 0, 0) > 1.0);
            print(seed == 3 && seed() == 3);
            print(spots(6, 12, 4).len() == 6);
            print(abs(-2 * noise(x, z, 9, 1)).highest() <= 3.0 && lowest(cells(x, z, 14, 2)) >= 0.0);
        "#).unwrap();
        assert!(!said.contains("false") && said.matches("true").count() == 9, "{said}");
        assert_eq!(run("print(noise(3.3, 4.1, 9, 1) == noise(3.3, 4.1, 9, 1))").unwrap(), "true");
    }

    #[test]
    fn wrong_scripts_say_where_and_endless_ones_end() {
        let land = land(20);
        let wrong = |script: &str| run(&land, script, &Value::Null, 1).err().unwrap();
        assert!(wrong("let a = 1;\npaint(\"rock\", 1);").contains("line 2"));
        assert!(wrong("paint(\"rock\", 1)").contains("no texture rock"));
        assert!(wrong("height(\"high\")").contains("number or field"));
        assert!(wrong("loop { }").contains("operations"));
        assert!(wrong("import \"x\" as x;").len() > 5);
        assert!(wrong("height(x / 0 + exp(100) * exp(100))").contains("no number"));
    }

    #[test]
    fn the_newest_paint_lies_above_and_the_edge_fades() {
        let land = land(80);
        let out = run(&land, "paint(7, 1); paint(8, 0.25); tint(\"#ff0000\", 1); shade(-0.5)", &Value::Null, 1).unwrap();
        let plan = Plan::new(&land, out, 20.0);
        let (mix, blend) = plan.mix(&|f| land.sample(f, Vec2::ZERO)).unwrap();
        assert_eq!((mix[0], mix[1], blend), ((7, 0.75), (8, 0.25), 1.0));
        assert_eq!(plan.color([128; 3], &|f| land.sample(f, Vec2::ZERO)), [128, 0, 0]);
        assert!(plan.mix(&|f| f[0]).is_none());
    }

    #[test]
    fn recipes_are_kept_and_described() {
        let folder = std::env::temp_dir().join(format!("paraworld-recipes-{}", std::process::id()));
        keep(&folder, "Moos_1", "// first\nheight(1)").unwrap();
        keep(&folder, "Moos_1", "// second\nheight(1)").unwrap();
        assert!(folder.join("Moos_1.rhai.old").is_file());
        assert!(keep(&folder, "../Moos", "").is_err());
        assert_eq!(about("// Moss\n// size\nheight(1) // no"), "Moss size");
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// The textures the recipes of the editor ask for.
    fn name_textures(land: &mut Land) {
        for (n, name) in ["talamoss", "talamossbig", "talamud", "taladirt", "talastone", "talasand", "talagrass", "talatuft", "talaviolet", "talagravel", "talatrail", "talapath",
            "talaclover", "taladrygrass", "talablueshort", "talablueclover", "talabluebloom", "talabluemoss", "talabluedry", "talabluetuft", "talabluefern"].into_iter().enumerate() {
            land.names.insert(name.into(), 20 + n as u32);
        }
    }

    #[test]
    fn the_recipes_of_the_editor_run() {
        let mut land = Rc::try_unwrap(land(200)).ok().unwrap();
        name_textures(&mut land);
        let land = Rc::new(land);
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/recipes");
        let mut count = 0;
        for path in std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()) {
            let script = std::fs::read_to_string(&path).unwrap();
            assert!(about(&script).contains("params:"), "{}", path.display());
            let start = Instant::now();
            for seed in [1, 2] {
                let out = run(&land, &script, &Value::Null, seed).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                println!("{} {seed}: {:?}, {:?}", path.display(), start.elapsed(), out.said);
                let plan = Plan::new(&land, out, 16.0);
                // A recipe that only paints leaves the form alone.
                assert_eq!(plan.heights().iter().any(|h| (h - 10.0).abs() > 1.0), script.contains("\nheight("), "{}", path.display());
                if let Ok(folder) = std::env::var("PARAWORLD_TEST_PICTURES") {
                    let colors = [(5, [40, 90, 95]), (20, [70, 95, 50]), (21, [50, 80, 45]), (22, [70, 50, 40]), (23, [75, 60, 62]), (24, [120, 112, 122]), (25, [70, 110, 160])];
                    plan.picture(&colors.map(|(i, c)| (i, Vec3::from_array(c.map(|v| v as f32)))).into(), 900)
                        .save(Path::new(&folder).join(format!("{}_{seed}.png", path.file_stem().unwrap().to_string_lossy()))).unwrap();
                }
            }
            count += 1;
        }
        assert!(count >= 2);
    }

    /// Pictures and heights of a recipe for looking at it outside of the editor.
    #[test]
    #[ignore = "draws files: PARAWORLD_TEST_PICTURES, PARAWORLD_TEST_RECIPE, PARAWORLD_TEST_SIDE"]
    fn draw_variations_of_a_recipe() {
        let get = |name: &str| std::env::var(name).unwrap();
        let mut land = Rc::try_unwrap(land(get("PARAWORLD_TEST_SIDE").parse().unwrap())).ok().unwrap();
        name_textures(&mut land);
        let land = Rc::new(land);
        let script = std::fs::read_to_string(get("PARAWORLD_TEST_RECIPE")).unwrap();
        let colors = [(5, [40, 90, 95]), (20, [70, 95, 50]), (21, [50, 80, 45]), (22, [70, 50, 40]), (23, [75, 60, 62]), (24, [120, 112, 122]), (25, [70, 110, 160])];
        for seed in 1..=6 {
            let plan = Plan::new(&land, run(&land, &script, &Value::Null, seed).unwrap(), 16.0);
            println!("{seed} {:?}", plan.out.said);
            let file = Path::new(&get("PARAWORLD_TEST_PICTURES")).join(format!("v{seed}"));
            plan.picture(&colors.map(|(i, c)| (i, Vec3::from_array(c.map(|v| v as f32)))).into(), 4000).save(file.with_extension("png")).unwrap();
            std::fs::write(file.with_extension("f32"), plan.heights().iter().flat_map(|h| h.to_le_bytes()).collect::<Vec<_>>()).unwrap();
        }
    }

    #[test]
    fn every_script_tool_is_routed() { for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap())); } }
}
