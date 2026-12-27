//! The landform brush for AI clients: profiles that shape, texture, colour and plant a
//! hill, cliff, path or river bed in one call.
use std::collections::HashMap;

use bevy::prelude::*;
use serde_json::{Map, Value, json};

use super::paint::hex;
use super::shape::{Done, given};
use super::{Line, World, holds, id, number, query, text, tool, within};
use crate::landform::{self, Cover, Form, Growth, Parts, Pick, Profile, Stroke, Thing};
use crate::{landform_ui, style, terrain_tools};

const FORMS: [(&str, Form); 4] = [("hill", Form::Hill), ("cliff", Form::Cliff), ("path", Form::Path), ("river_bed", Form::Bank)];
const COVERS: [&str; 3] = ["top", "slope", "foot"];

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    let cover = |about: &str| json!({"type": "object", "description": about, "properties": {
        "texture": {"type": ["string", "integer"], "description": "Id from list_textures, words for one fitting the surroundings such as rock or dirt|gravel, or keep"},
        "second": {"type": ["string", "integer"], "description": "Another one in patches between it, or keep for none"},
        "color": s("#rrggbb, or keep"), "brightness": n("Times the ground colour, 0.3 to 2"),
        "small_plants": {"type": "string", "enum": ["keep", "allow", "none"]}}});
    vec![
        tool("list_landforms", "Profiles for draw_landform: their form, size, covers and objects.", json!({"query": s("Words of the name")}), &[], true, false),
        tool("draw_landform", "Draw a hill, ridge, cliff, path or river bed in one undo step: shapes the ground and lays the textures, ground colour, small plants and objects \
            of a profile where they belong on it. A river bed brings no water; add it with make_river.", json!({
            "landform": s("Hill, Cliff, Path, River bed or a name from list_landforms"),
            "points": {"type": "array", "minItems": 1, "maxItems": 500, "description": "[x, z] places joined by a line; one is enough for a hill",
                "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3}},
            "radius": n("Metres to each side, 2 to 300; default that of the profile"), "height": n("Metres instead of that of the profile"),
            "other_side": b("Cliff: the high side is to the left of the line instead of the right. Hill: dig a hollow"),
            "curved": b("Round the corners, default true"), "variation": n("Another number gives another arrangement"),
            "shape": b("Default true"), "textures": b("Default true"), "colors": b("Default true"), "small_plants": b("Default true"),
            "objects": b("Default true")}), &["landform", "points"], false, false),
        tool("save_landform", "Make a profile for draw_landform and keep it for good; the user finds it in the Landform brush. Starts from the profile named in base, \
            or learns textures, colours, height, slope and natural objects from a copy (copy_original, copy_ground).", json!({
            "name": s("Its name; replaces a saved one of that name"), "base": s("Profile to start from, default the one of its form"),
            "learn_from": s("Name of a copy to learn from"), "form": {"type": "string", "enum": FORMS.map(|f| f.0)},
            "height": n("Metres: hill and cliff 1 to 150, path -5 to 10 above the ground, river bed 0.5 to 40 deep"), "radius": n("Metres to each side, 2 to 300"),
            "level": n("Share of the radius that is level: hilltop, plateau, way or bed, 0 to 0.9"), "face": n("Degrees of a cliff face, 40 to 82"),
            "rough": n("0 even to 1 wild"), "slope_from": n("Degrees from which ground counts as slope, 15 to 70"),
            "top": cover("Top of a hill, high side, the way, or the shore"), "slope": cover("Slope, cliff face, edge of the way, or the bank"),
            "foot": cover("Foot of a hill, low side, cut slopes beside a way, or the bed"),
            "style": s("Name from list_styles laid under the covers, or none"),
            "objects": {"type": "array", "maxItems": 24, "description": "Replaces its objects", "items": {"type": "object", "required": ["model"], "properties": {
                "model": s("Path from find_models"), "density": n("On 1000 square metres, 0.01 to 50, default 1"),
                "scale": {"type": "array", "minItems": 2, "maxItems": 2, "items": {"type": "number"}, "description": "[smallest, largest], default [0.85, 1.15]"},
                "spacing": n("Metres apart, default 6"), "sink": n("Metres into the ground, default 0.1"), "lean": n("0 upright to 1 along the slope"),
                "on": {"type": "array", "minItems": 1, "items": {"type": "string", "enum": COVERS}, "description": "Default top and foot"}}}},
            "objects_around": {"type": "object", "required": ["x", "z"], "description": "Or take the natural objects that stand around a place of the open map",
                "properties": {"x": n(""), "z": n(""), "radius": n("20 to 500, default 150")}}}), &["name"], false, false),
        tool("delete_landform", "Delete a saved profile. Cannot be undone.", json!({"name": s("From list_landforms")}), &["name"], false, true),
    ]
}

pub fn is_mine(name: &str) -> bool { matches!(name, "list_landforms" | "draw_landform" | "save_landform" | "delete_landform") }

fn named(name: &str) -> Result<Profile, String> {
    landform::library().into_iter().find(|p| p.name.eq_ignore_ascii_case(name.trim())).ok_or_else(|| format!("There is no landform {name:?}, see list_landforms"))
}

fn pick(value: &Value, before: &Pick) -> Result<Pick, String> {
    match value {
        Value::Null => Ok(before.clone()),
        Value::String(words) if words.trim().eq_ignore_ascii_case("keep") => Ok(Pick::Keep),
        Value::String(words) if words.trim().parse::<u32>().is_ok() => Ok(Pick::Id(words.trim().parse().unwrap())),
        Value::String(words) if !words.trim().is_empty() && words.len() < 100 => Ok(Pick::Near(words.trim().to_lowercase())),
        _ => id(value, "texture").map(Pick::Id),
    }
}

fn cover(value: &Value, old: &Cover) -> Result<Cover, String> {
    if value.is_null() { return Ok(old.clone()); }
    if !value.is_object() { return Err("A cover has to be an object".into()); }
    Ok(Cover {
        texture: pick(&value["texture"], &old.texture)?, second: pick(&value["second"], &old.second)?,
        color: match value["color"].as_str() { None => old.color, Some("keep") => None, Some(c) => Some(hex(c).ok_or("color has to look like #7f8a90")?) },
        light: within(value, "brightness", old.light, 0.3, 2.0)?,
        growth: match value["small_plants"].as_str() { None => old.growth, Some("keep") => Growth::Keep, Some("allow") => Growth::Allow, Some("none") => Growth::Bare,
            Some(_) => return Err("small_plants has to be keep, allow or none".into()) },
    })
}

fn heights(form: Form) -> (f32, f32) { match form { Form::Hill | Form::Cliff => (1.0, 150.0), Form::Path => (-5.0, 10.0), Form::Bank => (0.5, 40.0) } }

/// Change a profile as the call says.
fn changed(mut p: Profile, args: &Value) -> Result<Profile, String> {
    let (low, high) = heights(p.form);
    p.height = within(args, "height", p.height, low, high)?;
    p.width = within(args, "radius", p.width, 2.0, 300.0)?;
    p.level = within(args, "level", p.level, 0.0, 0.9)?;
    p.steep = within(args, "face", p.steep, 40.0, 82.0)?;
    p.rough = within(args, "rough", p.rough, 0.0, 1.0)?;
    p.rock = within(args, "slope_from", p.rock, 15.0, 70.0)?;
    for (i, name) in COVERS.iter().enumerate() { p.covers[i] = cover(&args[*name], &p.covers[i])?; }
    Ok(p)
}

fn about(p: &Profile) -> Value {
    let pick = |p: &Pick| match p { Pick::Keep => json!("keep"), Pick::Near(words) => json!(words), Pick::Id(id) => json!(id) };
    let covers: Map<String, Value> = COVERS.iter().zip(&p.covers).zip(p.form.parts()).map(|((name, c), title)| ((*name).to_owned(), json!({"is": title,
        "texture": pick(&c.texture), "second": pick(&c.second), "color": c.color.map(|c| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])), "brightness": c.light,
        "small_plants": match c.growth { Growth::Keep => "keep", Growth::Allow => "allow", Growth::Bare => "none" }}))).collect();
    json!({"name": p.name, "form": FORMS.iter().find(|f| f.1 == p.form).map(|f| f.0), "height": p.height, "radius": p.width, "level": p.level, "face": p.steep,
        "rough": p.rough, "slope_from": p.rock, "covers": covers, "style": p.style.as_ref().map(|s| &s.name), "built_in": landform::is_built_in(&p.name),
        "objects": p.things.iter().map(|t| json!({"model": t.model, "density": t.density, "scale": [t.scale.0, t.scale.1], "spacing": t.spacing,
            "on": COVERS.iter().zip(t.on).filter(|c| c.1).map(|c| c.0).collect::<Vec<_>>()})).collect::<Vec<_>>()})
}

impl World<'_, '_, '_, '_, '_> {
    pub(super) fn landform_call(&mut self, name: &str, args: &Value) -> Done {
        match name {
            "list_landforms" => Ok((text(json!(landform::library().iter().filter(|p| holds(&p.name, query(args))).take(60).map(about).collect::<Vec<_>>())), None)),
            "draw_landform" => self.draw_landform(args),
            "save_landform" => self.save_landform(args),
            _ => {
                let profile = named(args["name"].as_str().unwrap_or_default())?;
                if landform::is_built_in(&profile.name) { return Err("That one belongs to the editor and stays".into()); }
                profile.forget()?;
                self.state.landform.forget();
                Ok((text(format!("Deleted the landform {}", profile.name)), None))
            }
        }
    }

    fn draw_landform(&mut self, args: &Value) -> Done {
        let mut profile = named(args["landform"].as_str().unwrap_or_default())?;
        let line = Line::read(args)?;
        let radius = within(args, "radius", profile.width, 2.0, 300.0)?;
        let (low, high) = heights(profile.form);
        profile.height = within(args, "height", profile.height, low, high)?;
        let on = |name: &str| args[name].as_bool() != Some(false);
        let parts = Parts { shape: on("shape"), textures: on("textures"), colors: on("colors"), growth: on("small_plants"), objects: on("objects") };
        let mut way: Vec<Vec2> = line.0.iter().map(|p| p.0).collect();
        if on("curved") && way.len() > 2 {
            way = terrain_tools::spline(&way.iter().map(|p| Vec3::new(p.x, 0.0, p.y)).collect::<Vec<_>>()).iter().map(|p| p.xz()).collect();
        }
        let long: f32 = way.windows(2).map(|w| w[0].distance(w[1])).sum();
        if profile.form == Form::Cliff && long < 4.0 { return Err("A cliff needs a line of at least two points".into()); }
        if (long + radius * 2.0) * radius / 2.0 > landform::MOST_POINTS as f32 { return Err("That is too much ground for one call; use a smaller radius or split the line".into()); }
        let range = line.range(radius)?;
        let left_out = self.start(range)?;
        if parts.shape && let Some(reason) = self.edit.blocked() { return Err(reason.into()); }
        self.paint.ensure_library(self.client);
        let seen: HashMap<u32, f32> = landform::textures_near(way[way.len() / 2], self.paint, self.streaming);
        let textures = profile.textures(&self.paint.library, &seen);
        let fixed: Vec<u32> = profile.covers.iter().flat_map(|c| [&c.texture, &c.second]).filter_map(|p| if let Pick::Id(id) = p { Some(*id) } else { None }).collect();
        self.known(&fixed)?;
        let form = profile.form;
        let seed = within(args, "variation", 1.0, 0.0, 1e6)? as u32;
        let mut stroke = Stroke::new(profile, radius, args["other_side"].as_bool() == Some(true), parts, textures, seed, &self.edit.options.masks);
        self.edit.options.follow_rules = None;
        let mut any = false;
        for at in way { any |= stroke.reach(at, &mut |range| crate::area_tool::gather(range, self.edit, self.paint, self.streaming)); }
        if !any { return Err("There is no loaded ground there, use set_camera first".into()); }
        let done = landform_ui::carry_out(stroke, self.state, self.edit, self.paint, self.streaming, self.loaded, self.props, self.client);
        self.paint.end();
        self.finish();
        if !done.any() { return Err(format!("Nothing changed there.{left_out}")); }
        let first = if done.objects.is_empty() { None } else {
            self.with_props(|world, props, entities| world.props.place_all(props, &done.objects, entities)).first().copied()
        };
        let mut told = json!({"metres": long.round(), "square_metres": done.square_metres, "shaped": done.shaped, "painted": done.painted, "objects": done.objects.len(),
            "textures": COVERS.iter().zip(textures).filter(|t| t.1[0].is_some()).map(|(name, t)| json!({"on": name, "ids": t.iter().flatten().collect::<Vec<_>>()})).collect::<Vec<_>>()});
        if let Some(first) = first { told["first_object_id"] = json!(first); }
        if !left_out.is_empty() { told["note"] = json!(left_out.trim()); }
        Ok((text(told), Some(match form { Form::Hill => "AI: hill", Form::Cliff => "AI: cliff", Form::Path => "AI: path", Form::Bank => "AI: river bed" })))
    }

    fn save_landform(&mut self, args: &Value) -> Done {
        let name = args["name"].as_str().unwrap_or_default().trim().to_owned();
        if name.is_empty() || name.chars().count() > 60 { return Err("name has to be 1 to 60 letters".into()); }
        if landform::is_built_in(&name) { return Err("That name belongs to a landform of the editor; choose another".into()); }
        let form = match args["form"].as_str() {
            None => None,
            Some(form) => Some(FORMS.iter().find(|f| f.0 == form).ok_or("form has to be hill, cliff, path or river_bed")?.1),
        };
        let mut profile = if given(args, "learn_from") {
            let title = args["learn_from"].as_str().unwrap_or_default();
            let copied = self.state.mcp.copies.get(title).ok_or_else(|| format!("There is no copy {title:?}, see list_copies"))?;
            Profile::learn(name.clone(), String::new(), form.unwrap_or(Form::Hill), copied)?
        } else if given(args, "base") {
            named(args["base"].as_str().unwrap_or_default())?
        } else {
            landform::built_in().into_iter().find(|p| Some(p.form) == form).ok_or("Give a form, a base or a copy to learn from")?
        };
        if let Some(form) = form && form != profile.form {
            // Its sizes mean something else there.
            let other = landform::built_in().into_iter().find(|p| p.form == form).unwrap();
            profile = Profile { covers: other.covers.clone(), things: profile.things, style: profile.style, ..other };
        }
        profile.name = name;
        profile = changed(profile, args)?;
        if let Some(wanted) = args["style"].as_str() {
            profile.style = if wanted.eq_ignore_ascii_case("none") { None } else {
                Some(style::library().into_iter().find(|s| s.name.eq_ignore_ascii_case(wanted.trim())).ok_or_else(|| format!("There is no style {wanted:?}, see list_styles"))?)
            };
        }
        if let Some(objects) = args["objects"].as_array() {
            if objects.len() > 24 { return Err("At most 24 kinds of objects".into()); }
            profile.things = objects.iter().map(|o| {
                let scale: Vec<f32> = o["scale"].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).collect();
                let scale = match scale[..] { [] => (0.85, 1.15), [a, b] if a >= 0.05 && a <= b && b <= 100.0 => (a, b), _ => return Err("scale has to be [smallest, largest]".to_string()) };
                let on: Vec<&str> = o["on"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                Ok(Thing { model: self.known_model(&o["model"])?, density: within(o, "density", 1.0, 0.01, 50.0)?, scale, spacing: within(o, "spacing", 6.0, 0.5, 200.0)?,
                    sink: within(o, "sink", 0.1, -20.0, 50.0)?, lean: within(o, "lean", 0.0, 0.0, 1.0)?,
                    on: if on.is_empty() { [true, false, true] } else { COVERS.map(|c| on.contains(&c)) } })
            }).collect::<Result<_, _>>()?;
        } else if given(args, "objects_around") {
            let around = &args["objects_around"];
            let at = super::place(around)?;
            let radius = number(around, "radius")?.unwrap_or(150.0).clamp(20.0, 500.0);
            profile.things = landform_ui::things_around(at, radius, self.edit, self.streaming, self.loaded, self.props);
            if profile.things.is_empty() { return Err("No natural objects stand there twice".into()); }
        }
        let fixed: Vec<u32> = profile.covers.iter().flat_map(|c| [&c.texture, &c.second]).filter_map(|p| if let Pick::Id(id) = p { Some(*id) } else { None }).collect();
        self.known(&fixed)?;
        profile.keep()?;
        self.state.landform.forget();
        Ok((text(about(&profile)), None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_routed() {
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap()), "{tool}"); }
    }

    #[test]
    fn a_profile_takes_what_a_call_says() {
        let hill = landform::built_in().swap_remove(0);
        let new = changed(hill.clone(), &json!({"height": 40, "top": {"texture": 12, "second": "sand", "color": "#102030", "small_plants": "none"}, "slope": {"texture": "keep"}})).unwrap();
        assert_eq!((new.height, new.width), (40.0, hill.width));
        assert_eq!((&new.covers[0].texture, &new.covers[0].second, new.covers[0].color), (&Pick::Id(12), &Pick::Near("sand".into()), Some([16, 32, 48])));
        assert_eq!((new.covers[0].growth, &new.covers[1].texture, &new.covers[2]), (Growth::Bare, &Pick::Keep, &hill.covers[2]));
        for wrong in [json!({"height": 900}), json!({"top": 5}), json!({"foot": {"color": "red"}}), json!({"foot": {"texture": -3}}), json!({"slope": {"small_plants": "many"}})] {
            assert!(changed(hill.clone(), &wrong).is_err(), "{wrong}");
        }
    }
}
