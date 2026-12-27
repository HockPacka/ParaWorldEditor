// Malt eine Wiese aus: zwei Grasarten in langen Boegen, ein Kern darin, Bluetenbaender entlang der Raender, kleine Absaetze mit Erde, dunklem Fuss und heller Lippe, Erdzungen vor Felsen, Striche und warme und kalte Farbe. Fels und Wege bleiben frei.
// Gezeichnete Masken liegen mit Grund: Adern und Kies laufen vom Fels weg, Girlanden und Schweife folgen den Boegen, Moosinseln in freien Wiesen.
// Eine Zelle von 32 m fasst vier Texturen: neben Wegen, Hainen und Ufern lieber earth und stones gleich waehlen und moss wie second, sonst entstehen gerade Kanten (check_map, look).
// params: base, second, core, flower, earth, stones, moss (Texturen), base_tint, warm, cold, second_tint, core_tint, flower_tint, earth_tint (Bodenfarben), size (Meter der grossen Boegen), share (-0.5 wenig bis 0.5 viel von second), step (Hoehe der Absaetze in Metern), rock (Fels, der frei bleibt), strokes (Staerke der Striche 0 bis 1), ways (Liste der Wegtexturen), keep (Liste von Texturen, die samt Rand unberuehrt bleiben: Ufer, Platz, Hain), within (Umriss [[x, z], ..], nur darin malen, mit unregelmaessigem Rand), leave (Umriss, der frei bleibt, zum Beispiel fuer einen zweiten Lauf mit anderen Texturen), masks (Zahl der gezeichneten Stellen, sonst nach Flaeche)
let s = seed * 100;
let size = param("size", 210.0);
let second = param("second", "TalaBlueShort");
let core = param("core", "TalaBlueClover");
let flower = param("flower", "TalaBlueBloom");
let earth = param("earth", "TalaDirt");
let moss = param("moss", "TalaBlueMoss");
let rock = blur(texture(param("rock", "TalaStone")), 2);
// A little wider, so that grown over places of the road stay a road.
let road = 0 * x;
for w in param("ways", ["TalaTrail", "TalaPath"]) { road += texture(w); }
let road = blur(road, 4);
let kept = 0 * x;
for k in param("keep", []) { kept += texture(k); }
let from_kept = distance(smooth(0.2, 0.4, blur(kept, 2)));
let from_rock = distance(smooth(0.3, 0.6, rock));
let from_road = max(distance(smooth(0.05, 0.13, road)) - 1, 0);
let off_rock = smooth(1, 5, from_rock);
let off_road = smooth(3, 9, from_road + 2.5 * fbm(x, z, 11, s + 1));
let free = off_rock * off_road * smooth(1, 7, from_kept + 2 * fbm(x, z, 12, s + 31));
let within = param("within", []);
if within.len() > 2 { free = free * smooth(-9, 9, inside(within) + 26 * noise(x, z, 70, s + 32) + 9 * fbm(x, z, 20, s + 33)); }
let leave = param("leave", []);
if leave.len() > 2 { free = free * smooth(9, -9, inside(leave) + 26 * noise(x, z, 70, s + 32) + 9 * fbm(x, z, 20, s + 33)); }
let calm = smooth(6, 20, from_rock) * smooth(9, 24, from_road) * smooth(6, 22, from_kept) * smooth(0.5, 1, free);

// The long bends: metres inside the second grass, negative outside.
let qx = x + 0.30 * size * noise(x, z, 0.8 * size, s + 2) + 7 * noise(x, z, 38, s + 3);
let qz = z + 0.30 * size * noise(x, z, 0.8 * size, s + 4) + 7 * noise(x, z, 38, s + 5);
let f = noise(qx, qz, size, s + 6) + 0.35 * noise(qx, qz, 0.45 * size, s + 7) + param("share", 0.0);
let field = smooth(0.06, 0.10, f);
let far = distance(1 - field) - distance(field);
let rag = 1.7 * fbm(x, z, 8, s + 8);

// A low step under parts of the border.
let where_step = smooth(-0.05, 0.30, noise(x, z, 95, s + 9)) * calm;
let rise = param("step", 1.3) * where_step * smooth(-3.2, 1.0, far) * exp(-1 * max(far, 0) / 30);
height(ground() + rise + 0.35 * free * fbm(x, z, 42, s + 10));

let one = smooth(-1.6, 1.6, far + rag) * free;
// In places the border is soft.
let soft = smooth(0.0, 0.4, noise(x, z, 120, s + 11));
let one = mix(one, smooth(-13, 11, far + 5 * fbm(x, z, 15, s + 12)) * free, soft * (1 - where_step));
paint(param("base", "TalaGrass"), free);
paint(second, 0.95 * one);
let inner = 17 + 11 * noise(x, z, 80, s + 13);
let two = smooth(0, 5, far - inner + 3 * fbm(x, z, 10, s + 14)) * smooth(-0.30, 0.0, noise(x, z, 150, s + 15)) * free;
paint(core, 0.9 * two);

// Flowers follow the outside of a bend like a ribbon that swells and ends.
let swell = smooth(0.02, 0.50, noise(x, z, 78, s + 16)) * (1 - where_step);
let ribbon = smooth(2 + 11 * swell, 11 * swell - 2, abs(far + 21 + 5 * noise(x, z, 40, s + 17)) + 3.2 * fbm(x, z, 7, s + 18)) * smooth(0.1, 0.3, swell) * free;
paint(flower, 0.9 * ribbon);

// Drawn shapes, each where it has a reason.
fn way_of(f, px, pz) { [value(f, px + 5, pz) - value(f, px - 5, pz), value(f, px, pz + 5) - value(f, px, pz - 5)] }
fn chance(list, n) { list[floor(rand(n) * list.len() * 0.999).to_int()] }
let veins = 0 * x;
let gravel = 0 * x;
let chains = 0 * x;
let sweeps = 0 * x;
let islands = 0 * x;
let i = 0;
let laid = [0, 0, 0, 0];
let most = param("masks", clamp(size_x * size_z / 9000, 6, 60));
for p in spots(floor(most * 4).to_int(), 26, s + 40) {
    i += 1;
    let r = value(from_rock, p[0], p[1]);
    let w = value(from_road, p[0], p[1]);
    let e = value(far, p[0], p[1]);
    if value(from_kept, p[0], p[1]) < 16 { continue; }
    let n = s + 41 + 9 * i;
    let form = "_" + (1 + floor(rand(n) * 2.99)).to_int();
    if r > 3 && r < 15 && w > 14 && laid[0] < most * 0.35 {
        // Down from the rock: a vein of earth or fallen gravel.
        let d = way_of(from_rock, p[0], p[1]);
        let turn = atan2(d[1], d[0]) * 57.3 + 50 * (rand(n + 1) - 0.5);
        let long = 32 + 26 * rand(n + 2);
        let mx = p[0] + cos(turn / 57.3) * 0.34 * long;
        let mz = p[1] + sin(turn / 57.3) * 0.34 * long;
        if rand(n + 3) > 0.45 { veins = max(veins, stamp(chance(["ader", "rinnsal", "faecher"], n + 4) + form, mx, mz, long, turn)); }
        else { gravel = max(gravel, stamp("streu" + form, mx, mz, long, turn)); }
        laid[0] += 1;
    } else if abs(e + 9) < 9 && r > 20 && w > 14 && laid[1] < most * 0.3 {
        // Along the bend.
        let d = way_of(far, p[0], p[1]);
        let turn = atan2(d[0], -1 * d[1]) * 57.3 + if rand(n + 1) > 0.5 { 180 } else { 0 };
        if rand(n + 3) > 0.5 { chains = max(chains, stamp(chance(["girlande", "drift"], n + 4) + form, p[0], p[1], 34 + 24 * rand(n + 2), turn)); }
        else { sweeps = max(sweeps, stamp(chance(["schweif", "zug_lang", "zug_doppelt"], n + 4) + form, p[0], p[1], 46 + 34 * rand(n + 2), turn)); }
        laid[1] += 1;
    } else if abs(e) > 24 && r > 24 && w > 24 && laid[2] < most * 0.2 {
        islands = max(islands, stamp(chance(["inseln", "inseln", "niere", "schweif"], n + 4) + form, p[0], p[1], 40 + 30 * rand(n + 2), 360 * rand(n + 1)));
        laid[2] += 1;
    } else if w > 5 && w < 12 && r > 12 && laid[3] < most * 0.15 {
        // Beside the road.
        let d = way_of(from_road, p[0], p[1]);
        let turn = atan2(d[0], -1 * d[1]) * 57.3;
        gravel = max(gravel, stamp(chance(["streu", "trittspur", "streu"], n + 4) + form, p[0], p[1], 20 + 14 * rand(n + 2), turn));
        laid[3] += 1;
    }
}
paint(core, 0.85 * sweeps * free);
paint(moss, 0.9 * islands * free);
paint(flower, 0.9 * chains * free);

// Earth: a band below the step, tongues in front of the rock, trodden places beside the road.
let band = where_step * smooth(1.8, 0.2, abs(far + 2.6 + 0.8 * rag) - 1.6 * smooth(-0.2, 0.6, noise(x, z, 22, s + 19)));
let reach = 5 + 24 * pow(smooth(-0.15, 0.75, noise(x, z, 34, s + 20)), 1.4);
let tongue = smooth(reach, 0.45 * reach, from_rock + 3 * fbm(x, z, 9, s + 21)) * off_road * smooth(1, 7, from_kept);
let trodden = smooth(0.18, 0.50, noise(x, z, 52, s + 22)) * smooth(19, 7, from_road + 5 * fbm(x, z, 10, s + 23)) * off_rock * smooth(1.5, 4, from_road) * smooth(1, 7, from_kept);
let bare = clamp(max(max(max(band * free, 0.95 * tongue * off_rock), 0.85 * trodden), 0.95 * veins * free), 0, 1);
paint(earth, bare);
let stones = max(smooth(0.5, 0.9, bare) * smooth(0.20, 0.45, fbm(x, z, 17, s + 24)), gravel * free);
paint(param("stones", "TalaGravel"), 0.75 * stones);

// Colour: every texture its own, warm heights and cold hollows, strokes along the bends.
let form = blur(ground(), 5) - blur(ground(), 26);
let wash = noise(x + 40 * noise(x, z, 90, s + 25), z, 170, s + 26) + 0.45 * form;
let grass = free * (1 - bare);
tint(param("base_tint", "#4f5659"), grass);
tint(param("warm", "#565b60"), 0.85 * smooth(0.05, 0.75, wash) * grass);
tint(param("cold", "#3d4a66"), 0.75 * smooth(-0.10, -0.75, wash) * grass);
tint(param("second_tint", "#565c66"), 0.85 * one * (1 - bare));
tint(param("core_tint", "#565a66"), 0.85 * two * (1 - bare));
tint(param("core_tint", "#565a66"), 0.8 * sweeps * grass);
tint(param("moss_tint", "#6a6e78"), 0.85 * islands * grass);
tint(param("flower_tint", "#6a5580"), 0.9 * max(ribbon, chains) * grass);
tint(param("earth_tint", "#4d443f"), bare);
tint(param("stones_tint", "#5a5a5e"), stones);
let strokes = param("strokes", 0.6);
let long = noise(far + 2 * noise(x, z, 30, s + 27), 0.16 * x + 0.11 * z, 5.5, s + 28) * smooth(60, 15, abs(far)) * smooth(-0.35, 0.35, noise(x, z, 65, s + 30)) + 0.5 * noise(0.25 * qx + qz, 0.2 * qz, 9, s + 29);
shade(0.24 * strokes * long * grass);
shade(-0.42 * smooth(4.5, 0.8, abs(far + 2.4)) * (0.35 + 0.65 * where_step) * (1 - soft) * free);
shade(0.34 * smooth(3.2, 0.4, abs(far - 2.4)) * where_step * free);
shade(-0.30 * smooth(9, 1, from_rock) * off_rock * smooth(1, 7, from_kept));
soften_edges();
print("zweites Gras " + average(one) + ", Kern " + average(two) + ", Blueten " + average(ribbon) + ", Erde " + average(bare) + ", Masken " + laid[0] + " " + laid[1] + " " + laid[2] + " " + laid[3]);
