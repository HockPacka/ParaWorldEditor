//! Drawn ground for AI clients, see `figures`: figures and wandering borders with a step
//! under every texture edge, and mountains dressed in one rock.
use bevy::prelude::*;
use serde_json::{Value, json};
use wildstar_formats::area::data_write::ROAD;

use super::shape::{Done, given, region, with_place};
use super::{World, id, text, tool, within};
use crate::area_ops;
use crate::figures::{Dress, Kind, Plan, Settings};

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let i = |about: &str| json!({"type": "integer", "description": about});
    let kinds: Vec<&str> = Kind::ALL.iter().map(|k| k.1).collect();
    let about = Kind::ALL.iter().map(|k| format!("{}: {}", k.1, k.2.to_lowercase())).collect::<Vec<_>>().join(". ");
    vec![
        tool("draw_figures", &format!("Draw figures into level ground, one undo step: small steps in the land with a texture edge on them, a dark line at the foot and a light lip. \
            Also a wandering border between the ground that is there and a second one. Keeps off roads, water and slopes. Give each region one or two kinds of its own and \
            leave calm ground between them; many equal ones read as a pattern. {about}."), with_place(json!({
            "kinds": {"type": "array", "maxItems": 7, "items": {"type": "string", "enum": kinds}, "description": "Default moons and leaf; [] only draws the border"},
            "second": i("Texture id of raised ground and of the second ground, such as another grass"), "soil": i("Texture id at feet, veins and seams, such as dirt"),
            "accent": i("Texture id of hearts, such as moss or flowers"),
            "share": n("Share of the ground under figures, 0 to 0.5, default 0.12"), "smallest": n("Radius in metres, 6 to 150, default 14"), "largest": n("Radius in metres, 6 to 150, default 40"),
            "border": n("How clearly the border to the second ground is drawn, 0 for none, default 0.6"), "step": n("Times the height of the steps, about 1 m each; 0 only paints, up to 3, default 1"),
            "lines": n("Strength of the painted lines, 0 to 1, default 0.6"), "steepest": n("Degrees, steeper ground stays, 2 to 60, default 24"),
            "feather": n("Soft edge in metres, 0 to 200, default 16"), "seed": n("Another number gives another arrangement")})), &[], false, false),
        tool("dress_mountain", "Paint a mountain in one rock, one undo step: rock on its slopes, soil in its folds and at its foot, light crests and dark folds. Ledges and tops keep \
            what grows there. Choose ground a little larger than the mountain. Do it after shaping, instead of texture_by_rules and shade_ground.", with_place(json!({
            "rock": i("Texture id"), "fold": i("Texture id in folds, such as dirt or grass; default the rock"), "foot": i("Texture id at the foot, such as dirt; default what is there"),
            "from": n("Degrees from which the rock shows, 10 to 70, default 34"), "ragged": n("How uneven its edge is, 0 to 1, default 0.5"),
            "shade": n("Light and dark, 0 to 1, default 0.5"), "size": n("Metres of the folds, 6 to 60, default 14"), "feather": n("Soft edge in metres, 0 to 200, default 8")})), &["rock"], false, false),
    ]
}

/// Whether a tool is one of these.
pub fn is_mine(name: &str) -> bool { matches!(name, "draw_figures" | "dress_mountain") }

fn settings(args: &Value) -> Result<Settings, String> {
    let base = Settings::default();
    let kinds = match args["kinds"].as_array() {
        None if given(args, "kinds") => return Err("kinds has to be a list".into()),
        None => base.kinds,
        Some(list) => list.iter().map(|k| k.as_str().and_then(Kind::named).ok_or_else(|| format!("There is no figure {k}"))).collect::<Result<_, _>>()?,
    };
    let texture = |name: &str| given(args, name).then(|| id(&args[name], name)).transpose();
    let size = (within(args, "smallest", base.size.0, 6.0, 150.0)?, within(args, "largest", base.size.1, 6.0, 150.0)?);
    if size.0 > size.1 { return Err("smallest is larger than largest".into()); }
    Ok(Settings { kinds, size, cover: within(args, "share", base.cover, 0.0, 0.5)?, border: within(args, "border", base.border, 0.0, 1.0)?,
        step: within(args, "step", base.step, 0.0, 3.0)?, lines: within(args, "lines", base.lines, 0.0, 1.0)?, steepest: within(args, "steepest", base.steepest, 2.0, 60.0)?,
        feather: within(args, "feather", base.feather, 0.0, 200.0)?, textures: [texture("second")?, texture("soil")?, texture("accent")?],
        seed: within(args, "seed", 1.0, 0.0, 9999.0)? as u32 })
}

impl World<'_, '_, '_, '_, '_> {
    pub(super) fn figure_call(&mut self, name: &str, args: &Value) -> Done {
        if name == "draw_figures" { self.draw_figures(args) } else { self.dress_mountain(args) }
    }

    fn draw_figures(&mut self, args: &Value) -> Done {
        let settings = settings(args)?;
        self.known(&settings.textures.iter().flatten().copied().collect::<Vec<_>>())?;
        let points = region(args)?;
        let (low, high) = area_ops::bounds(&points).ok_or("That encloses no ground")?;
        let left_out = self.start((area_ops::world(low), area_ops::world(high)))?;
        let ground = self.begin(&points, 2)?;
        let wet = super::look::wet_points(&self.waters(), &points, &ground);
        let plan = {
            let reader = self.state.data.reader(self.streaming, self.loaded, self.edit);
            Plan::new(settings, &points, &ground, &|at| !wet.contains(&area_ops::key(at)) && reader.marks_and_zone(at).is_none_or(|m| m.0 & ROAD == 0))
        }.ok_or("There is only road or water there")?;
        let changed = plan.carry_out(&ground, self.edit, self.paint, self.streaming);
        self.paint.end();
        self.finish();
        if !changed { return Err(format!("Nothing changed there. The ground may be too steep or protected.{left_out}")); }
        let whole = |v: f32| v.round() as i32;
        let mut told = json!({"figures": plan.spots.len(), "first": plan.spots.iter().take(40).map(|s| json!({
            "kind": Kind::ALL.iter().find(|k| k.0 == s.kind).map(|k| k.1), "x": whole(s.at.x), "z": whole(s.at.y), "radius": whole(s.radius)})).collect::<Vec<_>>()});
        if !left_out.is_empty() { told["note"] = json!(left_out.trim()); }
        Ok((text(told), Some("AI: ground figures")))
    }

    fn dress_mountain(&mut self, args: &Value) -> Done {
        let base = Dress::default();
        let texture = |name: &str| given(args, name).then(|| id(&args[name], name)).transpose();
        let dress = Dress { rock: Some(id(&args["rock"], "rock")?), fold: texture("fold")?, foot: texture("foot")?, from: within(args, "from", base.from, 10.0, 70.0)?,
            ragged: within(args, "ragged", base.ragged, 0.0, 1.0)?, shade: within(args, "shade", base.shade, 0.0, 1.0)?, size: within(args, "size", base.size, 6.0, 60.0)?,
            feather: within(args, "feather", base.feather, 0.0, 200.0)? };
        self.known(&[dress.rock, dress.fold, dress.foot].into_iter().flatten().collect::<Vec<_>>())?;
        let points = region(args)?;
        let (low, high) = area_ops::bounds(&points).ok_or("That encloses no ground")?;
        let range = (area_ops::world(low), area_ops::world(high));
        let left_out = self.start(range)?;
        let more = dress.margin();
        let ground = crate::area_tool::gather((area_ops::key(range.0 - more), area_ops::key(range.1 + more)), self.edit, self.paint, self.streaming);
        let changed = dress.carry_out(&points, &ground, self.edit, self.paint, self.streaming);
        self.paint.end();
        self.finish();
        if !changed { return Err(format!("Nothing changed there. Nothing is steep enough, see from.{left_out}")); }
        Ok((text(format!("Mountain dressed.{left_out}")), Some("AI: mountain dressed")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_read_and_wrong_ones_refused() {
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap())); }
        let read = settings(&json!({"kinds": ["slabs"], "second": 7, "share": 0.2, "largest": 60})).unwrap();
        assert_eq!((read.kinds, read.textures, read.size), (vec![Kind::Slabs], [Some(7), None, None], (14.0, 60.0)));
        for wrong in [json!({"kinds": ["spiral"]}), json!({"kinds": "moons"}), json!({"smallest": 50, "largest": 20}), json!({"share": 2}), json!({"second": "grass"})] {
            assert!(settings(&wrong).is_err(), "{wrong}");
        }
    }
}
