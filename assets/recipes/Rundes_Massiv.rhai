// Rundes Massiv im Bergstil der DemoMap: verschmolzene Buckel, breite Rippen, Erde in den Falten, blauer Sand in Mulden.
// params: radius (Meter des Berges, 0 = aus der Flaeche), high (Hoehe), bumps (Buckel), rock, soil, sand (Texturen), sand_much (0 bis 1), knead (Knete der Form), fine (feine Falten und Absaetze, 0 = ruhig), rock_tint, soil_tint, sand_tint (Bodenfarben)
fn massif(size, high, bumps, knead, fine) {
    let s = seed() * 100;
    let u = x() + 15 * noise(x(), z(), 95, s + 1) + 5 * noise(x(), z(), 34, s + 2);
    let v = z() + 15 * noise(x(), z(), 95, s + 3) + 5 * noise(x(), z(), 34, s + 4);
    let cx = average(x());
    let cz = average(z());
    let out = 0 * x();
    let turn0 = rand(s) * 6.28;
    for i in 0..bumps {
        // The highest stands beside the middle, the others around it, lower towards the outside.
        let turn = turn0 + i * 2.4 + rand(s + i) * 0.7;
        let far = if i == 0 { 0.16 } else { 0.30 + 0.32 * rand(s + 20 + i) };
        let px = cx + cos(turn) * far * size;
        let pz = cz + sin(turn) * far * size;
        let radius = size * if i == 0 { 0.62 } else { 0.56 - 0.38 * far + 0.10 * rand(s + 40 + i) };
        let top = high * if i == 0 { 1.0 } else { 0.92 - 0.75 * far + 0.18 * rand(s + 60 + i) };
        let a = atan2(v - pz, u - px);
        let r = hypot(u - px, v - pz) / radius;
        let ribs = clamp(floor(radius / 17), 4, 9);
        let wind = 1.5 * noise(cos(a) * 1.4 + 9 * i, sin(a) * 1.4 + r * 0.9, 1.0, s + 10 + i);
        // Ribs of unlike width, with smaller folds on their backs that fade towards the top.
        let b = a + 0.34 * fine * sin(a + rand(s + 90 + i) * 6.28) + 0.19 * fine * sin(2 * a + rand(s + 100 + i) * 6.28);
        let deep = 1 + 0.55 * fine * noise(cos(a) * 1.7 + 5 * i, sin(a) * 1.7, 1.0, s + 110 + i);
        let fold = 1 - abs(sin(b * ribs / 2 + wind + rand(s + 80 + i) * 3));
        let less = 1 - abs(sin(b * (ribs * 1.5 + 1) + 2.1 * wind + rand(s + 120 + i) * 3));
        let r = r * (1 + 0.30 * deep * pow(fold, 1.7) * smooth(0.08, 0.5, r)
            + 0.075 * fine * pow(less, 1.5) * smooth(0.25, 0.65, r) * smooth(-0.35, 0.25, noise(x(), z(), 70, s + 130 + i)));
        out = grow(out, top * pow(cos(clamp(r, 0, 1) * 1.5708), 0.95), 13.0 * smooth(0, 12, out));
    }
    let lump = abs(noise(x(), z(), 52, s + 40)) - 0.28;
    let small = abs(noise(x(), z(), 24, s + 41)) - 0.28;
    let out = max(out + knead * (17 * lump + 4 * small) * smooth(2, 34, out), 0);
    // Single broken ledges at wandering heights, never all the way round.
    for i in 0..3 {
        let level = high * (0.24 + 0.22 * i + 0.08 * rand(s + 140 + i)) + 13 * noise(x(), z(), 85, s + 150 + i);
        let here = smooth(0.05, 0.38, noise(x(), z(), 64, s + 160 + i)) * fine * smooth(4, 16, out);
        let d = out - level;
        out = out - 0.95 * here * d * exp(-1 * (d / 7.5) * (d / 7.5));
    }
    // Fine wear on what is steep enough.
    let worn = ridged(x() + 9 * noise(x(), z(), 30, s + 171), z() + 9 * noise(x(), z(), 30, s + 172), 26, s + 173);
    max(out - 3.4 * fine * smooth(0.35, 0.8, worn) * smooth(6, 26, out), 0)
}

let size = param("radius", 0.0);
if size <= 0.0 { size = min(size_x, size_z) * 0.46; }
let high = param("high", 0.45 * size);
let up = massif(size, high, param("bumps", 6), param("knead", 1.0) * min(1.0, high / 70.0), param("fine", 1.0));
let h = blur(ground(), 14 ) * smooth(0, 6, up) + ground() * (1 - smooth(0, 6, up)) + up;
height(h);

// One rock: it lies on what stands out and more towards the top, dark soil in the folds.
let rough = fbm(x, z, 9, seed + 501);
let broad = fbm(x, z, 36, seed + 502);
let out = ridges(h, 12) - hollows(h, 12) + 0.6 * (ridges(h, 30) - hollows(h, 30));
let share = clamp(up / high, 0, 1);
let on = smooth(1.0, 2.8, up + 1.2 * rough);
let stone = smooth(-0.30, 0.30, out - 0.10 + 0.62 * share + 0.55 * broad + 0.25 * rough);
let steep = slope(h);
let blue = smooth(0.62, 0.95, hollows(h, 34) + 0.7 * broad + 0.15 * rough + 0.25) * smooth(44, 34, steep) * smooth(0.05, 0.2, share) * param("sand_much", 1.0);
paint(param("soil", "TalaDirt"), on);
paint(param("rock", "TalaStone"), on * stone * (1 - blue));
paint(param("sand", "TalaSand"), on * smooth(0.35, 0.75, blue));

// Soil that has slid onto the meadow: broad below some folds, none at all in other places.
let slid = smooth(-0.15, 0.55, noise(x, z, 62, seed + 503) + 0.35 * broad);
let lies = (1 - on) * smooth(0.0, 0.45, smooth(3 + 20 * slid, 0, distance(on)) * (0.25 + slid) - 0.30 + 0.40 * rough + 0.30 * broad);
paint(param("soil", "TalaDirt"), 0.85 * lies);

// The ground colour belongs to the texture (measured on Pyramide and Zwillinge), hardly any beyond that:
// dark folds and a dusky seam at the foot.
tint(param("soil_tint", "#413f47"), max(on, 0.85 * lies));
tint(param("rock_tint", "#56514f"), on * stone * (1 - blue));
tint(param("sand_tint", "#55555e"), on * smooth(0.35, 0.75, blue));
shade(-0.26 * hollows(h, 14) * on);
shade(-0.24 * on * smooth(0.20, 0.02, share) * (0.35 + 0.65 * smooth(-0.4, 0.4, noise(x, z, 48, seed + 504))));
print("steil im Mittel " + average(steep * on) / max(average(on), 0.01));
