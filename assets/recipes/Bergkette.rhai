// Lange Kette runder Buckel als Rand einer Zone, Rippen nach beiden Seiten, niedriger Pass. Fels, Erde in Falten, Sand in Mulden.
// params: points ([[x,z],..] Kammlinie, sonst quer durch die Flaeche), wide (halbe Breite), high (Hoehe), pass (Lage des Passes 0 bis 1, negativ = keiner), rock, soil, sand (Texturen), rock_tint, soil_tint, sand_tint (Bodenfarben), sand_much, fine (0 = ruhig)
// One round bump with ribs of unlike width, grown together with what is there.
fn bump(out, u, v, px, pz, radius, top, point, s, fine) {
    let a = atan2(v - pz, u - px);
    let r = hypot(u - px, v - pz) / radius;
    let ribs = clamp(floor(radius / 17), 4, 9);
    let wind = 1.5 * noise(cos(a) * 1.4 + s, sin(a) * 1.4 + r * 0.9, 1.0, s + 10);
    let b = a + 0.34 * fine * sin(a + rand(s + 90) * 6.28) + 0.19 * fine * sin(2 * a + rand(s + 100) * 6.28);
    let deep = 1 + 0.55 * fine * noise(cos(a) * 1.7 + s, sin(a) * 1.7, 1.0, s + 110);
    let fold = 1 - abs(sin(b * ribs / 2 + wind + rand(s + 80) * 3));
    let less = 1 - abs(sin(b * (ribs * 1.5 + 1) + 2.1 * wind + rand(s + 120) * 3));
    let r = r * (1 + 0.30 * deep * pow(fold, 1.7) * smooth(0.08, 0.5, r)
        + 0.075 * fine * pow(less, 1.5) * smooth(0.25, 0.65, r) * smooth(-0.35, 0.25, noise(x(), z(), 70, s + 130)));
    grow(out, top * pow(cos(clamp(r, 0, 1) * 1.5708), point), 13.0 * smooth(0, 12, out))
}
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
let u = x + 15 * noise(x, z, 95, s + 1) + 5 * noise(x, z, 34, s + 2);
let v = z + 15 * noise(x, z, 95, s + 3) + 5 * noise(x, z, 34, s + 4);

let wide = param("wide", 0.20 * min(size_x, size_z));
let line = param("points", []);
if line.len() < 2 {
    // Along the longer side, swinging.
    line = [];
    for i in 0..9 {
        let t = i / 8.0;
        let swing = 0.07 * sin(t * 6.0 + rand(s) * 6.28);
        if size_x >= size_z { line.push([cx + (t - 0.5) * (size_x - 2.5 * wide), cz + swing * size_z]); }
        else { line.push([cx + swing * size_x, cz + (t - 0.5) * (size_z - 2.5 * wide)]); }
    }
}
let high = param("high", 0.80 * wide);
let gap = param("pass", 0.3 + 0.4 * rand(s + 7));
let long = 0.0;
for i in 1..line.len() { long += hypot(line[i][0] - line[i - 1][0], line[i][1] - line[i - 1][1]); }
let count = max(3, floor(long / (0.62 * wide)));
let up = 0 * x;
for i in 0..=count.to_int() {
    let t = i / (count * 1.0);
    let far = t * long;
    let k = 1;
    while k < line.len() - 1 {
        let part = hypot(line[k][0] - line[k - 1][0], line[k][1] - line[k - 1][1]);
        if far <= part { break; }
        far -= part;
        k += 1;
    }
    let dx = line[k][0] - line[k - 1][0];
    let dz = line[k][1] - line[k - 1][1];
    let part = max(hypot(dx, dz), 1.0);
    let px = line[k - 1][0] + dx * min(far / part, 1.0) + (rand(s + 200 + i) - 0.5) * 0.3 * wide;
    let pz = line[k - 1][1] + dz * min(far / part, 1.0) + (rand(s + 230 + i) - 0.5) * 0.3 * wide;
    let low = if gap >= 0.0 && abs(t - gap) < 0.6 * wide / long { 0.45 } else { 1.0 };
    let ends = 0.55 + 0.45 * smooth(0.0, 0.18, min(t, 1 - t));
    let top = high * low * ends * (0.66 + 0.34 * rand(s + 260 + i));
    up = bump(up, u, v, px, pz, wide * (0.84 + 0.22 * rand(s + 290 + i)), top, 0.9 + 0.3 * rand(s + 320 + i), s + 7 * i, fine);
    if rand(s + 350 + i) > 0.45 {
        // A foothill to one side.
        let side = if rand(s + 380 + i) > 0.5 { 1.0 } else { -1.0 };
        up = bump(up, u, v, px - dz / part * side * 0.72 * wide, pz + dx / part * side * 0.72 * wide, wide * (0.44 + 0.16 * rand(s + 410 + i)), high * low * (0.26 + 0.16 * rand(s + 440 + i)), 0.95, s + 7 * i + 3, fine);
    }
}
let up = wear(up, high, s, min(1.0, high / 70.0), fine);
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
