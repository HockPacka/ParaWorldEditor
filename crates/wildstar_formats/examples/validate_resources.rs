//! Loads real client files with the native readers and resolves their references.
//!
//! usage: cargo run --release -p wildstar_formats --example validate_resources -- <client root> [step]
//! `step` = test every n-th file per type (default 1 = all, 0 = skip that type counts only).
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;
use wildstar_formats::{area::RawArea, assets::*, i3, m3, sky, tbl, tex};

#[derive(Default)]
struct Stat {
    tried: usize,
    ok: usize,
    errors: BTreeMap<String, usize>,
    examples: Vec<String>,
}

impl Stat {
    fn fail(&mut self, path: &Path, msg: String) {
        let key: String = msg.chars().take(110).collect();
        *self.errors.entry(key).or_default() += 1;
        if self.examples.len() < 5 {
            self.examples.push(format!("{} -> {}", path.display(), msg));
        }
    }
    fn report(&self, name: &str) {
        println!("{name:10} tried {:6} ok {:6} failed {:6}", self.tried, self.ok, self.tried - self.ok);
        let mut e: Vec<_> = self.errors.iter().collect();
        e.sort_by(|a, b| b.1.cmp(a.1));
        for (k, v) in e.iter().take(6) {
            println!("    {v:6} x {k}");
        }
        for x in &self.examples {
            println!("    e.g. {x}");
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = args.get(1).expect("client root");
    let step: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1).max(1);
    let roots = AssetRoots::discover(Path::new(root)).expect("roots");
    let t = Instant::now();
    let index = AssetIndex::build(roots);
    println!("index: {} files in {:.1}s, area {} tex {} m3 {} i3 {} sky {} tbl {}", index.file_count(), t.elapsed().as_secs_f32(),
        index.extensions(&["area"]), index.extensions(&["tex"]), index.extensions(&["m3"]), index.extensions(&["i3"]), index.extensions(&["sky"]), index.extensions(&["tbl"]));

    let mut files: BTreeMap<&str, Vec<std::path::PathBuf>> = BTreeMap::new();
    for ext in ["area", "tex", "m3", "i3", "sky", "tbl"] {
        files.insert(ext, Vec::new());
    }
    for key in walk(Path::new(root)) {
        let ext = key.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if let Some(v) = files.get_mut(ext.as_str()) {
            v.push(key);
        }
    }
    for v in files.values_mut() {
        v.sort();
    }

    // --- tables used for reference checks
    let mut layer_ids = BTreeMap::new();
    let mut sky_ids = BTreeMap::new();
    if let Some(p) = index.resolve("DB/WorldLayer.tbl") {
        match tbl::Table::read_file(&p.path).and_then(|t| tbl::world_layers(&t)) {
            Ok(l) => layer_ids = l.into_iter().collect(),
            Err(e) => println!("WorldLayer.tbl: {e}"),
        }
    } else {
        println!("WorldLayer.tbl not found in index");
    }
    if let Some(p) = index.resolve("DB/WorldSky.tbl") {
        match tbl::Table::read_file(&p.path).and_then(|t| tbl::world_skies(&t)) {
            Ok(l) => sky_ids = l.into_iter().collect(),
            Err(e) => println!("WorldSky.tbl: {e}"),
        }
    }
    println!("WorldLayer rows {} WorldSky rows {}", layer_ids.len(), sky_ids.len());

    // --- WorldLayer texture references
    let mut layer_missing = 0;
    for l in layer_ids.values() {
        for p in [&l.color_map, &l.normal_map] {
            if !p.is_empty() && index.resolve(p).is_none() {
                layer_missing += 1;
                if layer_missing <= 5 {
                    println!("  WorldLayer {} missing texture {p}", l.id);
                }
            }
        }
    }
    println!("WorldLayer texture references missing: {layer_missing}");

    // --- tbl
    let mut s = Stat::default();
    for p in files["tbl"].iter() {
        s.tried += 1;
        match tbl::Table::read_file(p) {
            Ok(_) => s.ok += 1,
            Err(e) => s.fail(p, e),
        }
    }
    s.report("tbl");

    // --- sky
    let mut s = Stat::default();
    let mut sky_model_missing = 0usize;
    for p in files["sky"].iter().step_by(1) {
        s.tried += 1;
        match std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| sky::read_sky(&b)) {
            Ok(f) => {
                s.ok += 1;
                let _ = f;
            }
            Err(e) => s.fail(p, e),
        }
    }
    s.report("sky");
    let _ = &mut sky_model_missing;

    // --- area (with reference resolution)
    let mut s = Stat::default();
    let (mut props, mut props_found, mut layer_unknown, mut sky_unknown) = (0usize, 0usize, 0usize, 0usize);
    let mut missing_models: BTreeMap<String, usize> = BTreeMap::new();
    let mut cells = 0usize;
    for p in files["area"].iter().step_by(step * 8) {
        s.tried += 1;
        match RawArea::from_path(p) {
            Ok(a) => {
                s.ok += 1;
                cells += a.cell_count();
                let r = index.area_report(&a);
                props += r.models_total;
                props_found += r.models_found;
                for m in r.missing_models {
                    *missing_models.entry(m).or_default() += 1;
                }
                layer_unknown += r.unique_layer_ids.iter().filter(|id| !layer_ids.contains_key(id)).count();
                sky_unknown += r.unique_sky_ids.iter().filter(|id| !sky_ids.contains_key(id)).count();
            }
            Err(e) => s.fail(p, e),
        }
    }
    s.report("area");
    println!("    cells {cells}, props {props} (model file found {props_found}), WorldLayer ids not in table {layer_unknown}, WorldSky ids not in table {sky_unknown}");
    let mut mm: Vec<_> = missing_models.into_iter().collect();
    mm.sort_by(|a, b| b.1.cmp(&a.1));
    for (m, c) in mm.iter().take(8) {
        println!("    missing model x{c}: {m}");
    }

    // --- tex
    let mut s = Stat::default();
    for p in files["tex"].iter().step_by(step * 20) {
        s.tried += 1;
        match std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| tex::decode_tex(&b, 256).or_else(|_| tex::decode_tex(&b, 16384)).map(|_| ())) {
            Ok(()) => s.ok += 1,
            Err(e) => s.fail(p, e),
        }
    }
    s.report("tex");

    // --- m3 (with texture references)
    let mut s = Stat::default();
    let (mut tex_refs, mut tex_found) = (0usize, 0usize);
    let mut missing_tex: BTreeMap<String, usize> = BTreeMap::new();
    for p in files["m3"].iter().step_by(step * 20) {
        s.tried += 1;
        match std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| m3::read_m3(&b)) {
            Ok(m) => {
                s.ok += 1;
                for t in &m.textures {
                    if t.name.is_empty() {
                        continue;
                    }
                    tex_refs += 1;
                    let n = if t.name.to_ascii_lowercase().ends_with(".tex") { t.name.clone() } else { format!("{}.tex", t.name) };
                    if index.resolve(&n).is_some() {
                        tex_found += 1;
                    } else {
                        *missing_tex.entry(n).or_default() += 1;
                    }
                }
            }
            Err(e) => s.fail(p, e),
        }
    }
    s.report("m3");
    println!("    texture references {tex_refs}, resolved {tex_found}");
    let mut by_dir: BTreeMap<String, usize> = BTreeMap::new();
    for (n, c) in &missing_tex {
        let d: Vec<&str> = n.split(|c: char| c == '\\' || c == '/').take(3).collect();
        *by_dir.entry(d.join("/")).or_default() += c;
    }
    let mut bd: Vec<_> = by_dir.into_iter().collect();
    bd.sort_by(|a, b| b.1.cmp(&a.1));
    for (d, c) in bd.iter().take(8) {
        println!("    unresolved in {d}: {c}");
    }
    let mut mt: Vec<_> = missing_tex.into_iter().collect();
    mt.sort_by(|a, b| b.1.cmp(&a.1));
    for (m, c) in mt.iter().take(6) {
        println!("    missing texture x{c}: {m}");
    }

    // --- i3 models + sectors
    let (mut sm, mut ss) = (Stat::default(), Stat::default());
    for p in files["i3"].iter().step_by(step) {
        let Ok(b) = std::fs::read(p) else { continue };
        if i3::is_model(&b) {
            sm.tried += 1;
            match i3::read_model(&b) {
                Ok(_) => sm.ok += 1,
                Err(e) => sm.fail(p, e),
            }
        } else if i3::is_sector(&b) {
            ss.tried += 1;
            match i3::read_sector(&b) {
                Ok(_) => ss.ok += 1,
                Err(e) => ss.fail(p, e),
            }
        }
    }
    sm.report("i3 model");
    ss.report("i3 sector");
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}
