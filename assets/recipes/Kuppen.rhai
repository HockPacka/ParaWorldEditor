// Gruppe voller runder Kuppen dicht beisammen, weiche Gassen dazwischen. Mit snow liegt Schnee auf allem, was flach ist; mit moss gruene Koepfe.
// params: count (Zahl), high (Hoehe der groessten), cover (Textur oben, zum Beispiel TalaSnow oder TalaMoss, leer = keine), cover_tint, rock, soil, sand (Texturen), rock_tint, soil_tint, sand_tint (Bodenfarben), sand_much, valley ([[x,z],..] Linie, die frei bleibt, zum Beispiel ein Weg), valley_wide (halbe Breite davon), fine (0 = ruhig)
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
let fine = param("fine", 0.6);
let side = min(size_x, size_z);
let high = param("high", 0.20 * side);
let count = param("count", 7);
let u = x + 13 * noise(x, z, 90, s + 1) + 5 * noise(x, z, 34, s + 2);
let v = z + 13 * noise(x, z, 90, s + 3) + 5 * noise(x, z, 34, s + 4);
let up = 0 * x;
let i = 0;
for q in spots(count, 0.24 * side, s + 5) {
    let p = [cx + (q[0] - cx) * 0.70, cz + (q[1] - cz) * 0.70];
    let edge = min(min(p[0] - cx + size_x / 2, cx + size_x / 2 - p[0]), min(p[1] - cz + size_z / 2, cz + size_z / 2 - p[1]));
    let radius = min(side * (0.12 + 0.14 * rand(s + 20 + i)), edge - 14);
    if radius > 16 {
        let r = hypot(u - p[0], (v - p[1]) * (0.86 + 0.3 * rand(s + 40 + i))) / radius;
        let a = atan2(v - p[1], u - p[0]);
        let r = r * (1 + 0.11 * pow(1 - abs(sin(a * 2.5 + 1.8 * noise(cos(a) * 1.4 + i, sin(a) * 1.4, 1.0, s + 60 + i))), 2.0) * smooth(0.2, 0.7, r));
        let top = high * radius / (0.28 * side) * (0.8 + 0.35 * rand(s + 80 + i));
        up = grow(up, top * pow(max(1 - pow(clamp(r, 0, 1), 2.4), 0), 0.72), 8.0 * smooth(0, 10, up));
    }
    i += 1;
}
let valley = param("valley", []);
if valley.len() > 1 { up = up * smooth(0, 1, (line(valley) + 9 * noise(x, z, 46, s + 90) + 4 * fbm(x, z, 17, s + 91) - param("valley_wide", 20.0)) / 48); }
let up = wear(up, high, s, 0.35, fine);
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

let cover = param("cover", "");
if cover != "" {
    let lies = smooth(43, 33, steep + 6 * broad + 3 * rough) * smooth(0.22, 0.45, share + 0.10 * broad) * on;
    paint(cover, lies);
    tint(param("cover_tint", "#808080"), lies);
}
