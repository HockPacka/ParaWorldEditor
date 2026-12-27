// Hochwiese mit Felswand ringsum: gebrochene Kante, Schuttfuss, eine Seite laeuft als begehbarer Hang aus.
// params: outline ([[x,z],..] Rand, sonst eine runde Flaeche), high (Hoehe), ramp (Richtung des Hangs in Grad), top (Textur der Wiese), top_tint, rock, soil, sand (Texturen), rock_tint, soil_tint, sand_tint (Bodenfarben), sand_much, fine (0 = ruhig)
let s = seed * 100;
let fine = param("fine", 1.0);
let side = min(size_x, size_z);
let high = param("high", 0.11 * side);
let shape = param("outline", []);
let far = if shape.len() >= 3 { inside(shape) } else {
    let a = atan2(z - cz, x - cx);
    let r = 0.34 * side * (1 + 0.24 * noise(cos(a) * 1.2, sin(a) * 1.2, 1.0, s + 1) + 0.10 * noise(cos(a) * 3, sin(a) * 3, 1.0, s + 2));
    r - hypot(x - cx, z - cz)
};
let t = param("ramp", 360.0 * rand(s + 7)) * 0.017453;
let along = ((x - cx) * cos(t) + (z - cz) * sin(t));
let across = abs((z - cz) * cos(t) - (x - cx) * sin(t));
let slow = smooth(0.0, 0.22 * side, along) * smooth(0.22 * side, 0.09 * side, across + 14 * noise(x, z, 60, s + 8));
// Slabs have broken off the edge.
let far = far + 14 * noise(x, z, 74, s + 3) + (1 - smooth(0.0, 0.5, slow)) * fine * (7 * (blur(cell_value(x + 6 * noise(x, z, 30, s + 5), z + 6 * noise(x, z, 30, s + 12), 23, s + 4), 2.2) - 0.5) + 3 * noise(x, z, 11, s + 6));
// The wall: sheer above, a foot of debris, now and then a ledge.
let lift = 1 + 0.16 * noise(x, z, 130, s + 9);
let ledge = smooth(0.0, 0.4, noise(x, z, 58, s + 10)) * fine;
let wall = 0.26 * smooth(-13, 1, far) + (0.74 - 0.24 * ledge) * smooth(0, 9, far) + 0.24 * ledge * smooth(13, 20, far);
let easy = smooth(-0.13 * side, 0.15 * side, far);
let up = high * lift * mix(wall, easy, slow) + 2.2 * fbm(x, z, 60, s + 11) * smooth(14, 40, far);
let up = max(up, 0);
let h = blur(ground(), 14) * smooth(0, 5, up) + ground() * (1 - smooth(0, 5, up)) + up;
height(h);

let rough = fbm(x, z, 9, seed + 501);
let broad = fbm(x, z, 36, seed + 502);
let steep = slope(h);
let share = clamp(up / high, 0, 1);
let rock = smooth(33, 43, steep + 4 * rough + 5 * broad) * smooth(1, 4, up);
let soil = (1 - 0.6 * slow) * max(smooth(20, 30, steep + 5 * rough + 7 * broad) * smooth(0.5, 3, up), smooth(9, 2, abs(far - 11) + 5 * rough) * smooth(0.6, 0.8, share) * (1 - slow));
let green = param("top", "");
if green != "" {
    let on = smooth(16, 30, far + 7 * broad + 3 * rough) * smooth(0.5, 0.75, share);
    paint(green, on);
    tint(param("top_tint", "#525942"), on);
}
paint(param("soil", "TalaDirt"), soil);
paint(param("rock", "TalaStone"), rock);
tint(param("soil_tint", "#413f47"), soil);
tint(param("rock_tint", "#56514f"), rock);
shade(-0.24 * hollows(h, 12) * max(soil, rock));
shade(0.16 * ridges(h, 9) * rock);
print("steil im Mittel " + average(steep * rock) / max(average(rock), 0.01));
