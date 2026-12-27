// Ein hoher Gipfel, von dem lange Felsgrate wie Wurzeln ausschwingen, dazwischen Buchten fuer Wiese.
// params: radius (Meter bis zu den laengsten Spitzen), high (Hoehe), roots (Zahl der Grate), rock, soil, sand (Texturen), rock_tint, soil_tint, sand_tint (Bodenfarben), sand_much, fine (0 = ruhig)
// Lumps, single broken ledges at wandering heights and fine wear.
fn wear(out, high, s, knead, fine) {
    let lump = abs(noise(x(), z(), 52, s + 40)) - 0.28;
    let small = abs(noise(x(), z(), 24, s + 41)) - 0.28;
    let out = max(out + knead * (17 * lump + 4 * small) * smooth(2, 34, out), 0);
    for i in 0..3 {
        let level = high * (0.24 + 0.22 * i + 0.08 * rand(s + 140 + i)) + 13 * noise(x(), z(), 85, s + 150 + i);
        let here = smooth(0.05, 0.38, noise(x(), z(), 64, s + 160 + i)) * fine * smooth(4, 16, out);
        let d = out - level;
        out = out - 0.95 * here * d * exp(-1 * (d / 7.5) * (d / 7.5));
    }
    let worn = ridged(x() + 9 * noise(x(), z(), 30, s + 171), z() + 9 * noise(x(), z(), 30, s + 172), 26, s + 173);
    max(out - 3.4 * fine * smooth(0.35, 0.8, worn) * smooth(6, 26, out), 0)
}
let s = seed * 100;
let fine = param("fine", 1.0);
let size = param("radius", 0.0);
if size <= 0.0 { size = min(size_x, size_z) * 0.45; }
let high = param("high", 0.52 * size);
let roots = param("roots", 6);
let px = cx + (rand(s + 1) - 0.5) * 0.2 * size;
let pz = cz + (rand(s + 2) - 0.5) * 0.2 * size;
// Lines are bent in the places given to the parts below.
let bx = 13 * noise(x, z, 80, s + 3) + 4 * noise(x, z, 28, s + 4);
let bz = 13 * noise(x, z, 80, s + 5) + 4 * noise(x, z, 28, s + 6);
let up = high * pow(max(1 - hypot(x + bx - px, z + bz - pz) / (0.50 * size), 0), 1.15);
for i in 0..roots {
    let turn = 6.2832 * (i + 0.6 * (rand(s + 10 + i) - 0.5)) / roots + rand(s + 7) * 6.28;
    let swing = (0.5 + 0.9 * rand(s + 30 + i)) * if rand(s + 50 + i) > 0.25 { 1.0 } else { -1.0 };
    let long = size * (0.58 + 0.42 * rand(s + 70 + i));
    let start = high * (0.60 + 0.30 * rand(s + 90 + i));
    let way = [];
    let qx = px;
    let qz = pz;
    for k in 0..=14 {
        let t = k / 14.0;
        let crest = start * (pow(1 - t, 1.05) + 0.07 * sin(9 * t + i) * (1 - t)) + 0.07 * high * (1 - t);
        way.push([qx, qz, crest]);
        let a = turn + swing * pow(t, 1.3);
        qx += cos(a) * long / 15;
        qz += sin(a) * long / 15;
    }
    let crest = line_height(way);
    let wide = 0.10 * size + 0.44 * crest;
    let d = (line(way) + 7 * noise(x + bx, z + bz, 46, s + 110 + i) * smooth(3, 20, line(way))) / wide;
    up = grow(up, crest * pow(max(1 - d * d, 0), 1.15), 15.0 * smooth(0, 12, up));
}
let up = wear(up, high, s, 1.1 * min(1.0, high / 70.0), fine);
let h = blur(ground(), 14) * smooth(0, 6, up) + ground() * (1 - smooth(0, 6, up)) + up;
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
