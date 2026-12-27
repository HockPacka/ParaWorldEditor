// Flache Senke in der Wiese: weiche Flaeche, zweite Art im Inneren, feuchter Kern. Auch fuer Klee, Heide, Kahlstellen und Kuppen.
// params: outer, inner, core (Texturen), deep (Meter, negativ hebt), long und wide (Meter), turn (Grad), dark (Schatten im Kern 0 bis 1)
let long = param("long", min(size_x, size_z) * 0.66);
let wide = param("wide", long * 0.5);
let turn = param("turn", 360.0 * rand(seed)) * 0.017453;
let u = (x - cx) * cos(turn) + (z - cz) * sin(turn);
let v = (z - cz) * cos(turn) - (x - cx) * sin(turn);
// A bent oval whose edge wanders; one side is clearer than the other.
let v = v + 0.35 * wide * (u / long * 2) * (u / long * 2) * if rand(seed + 5) > 0.5 { 1.0 } else { -1.0 };
let wander = 0.26 * fbm(x, z, long * 0.28, seed + 11) + 0.10 * noise(x, z, 7, seed + 12);
let r = hypot(u / long * 2, v / wide * 2) + wander;
let clear = 0.10 + 0.22 * (0.5 + 0.5 * noise(x, z, long * 0.5, seed + 13));
let h = ground() - param("deep", 2.0) * smooth(1.05, 0.1, blur(r, 4));
height(h);
let outer = smooth(1.0, 1.0 - clear * 2, r);
let inner = smooth(0.66, 0.42, r + 0.22 * noise(x, z, 13, seed + 21));
let core = smooth(0.36, 0.22, r + 0.18 * noise(x, z, 6, seed + 31));
paint(param("outer", "TalaMoss"), 0.92 * outer);
paint(param("inner", "TalaMossBig"), 0.85 * inner);
paint(param("core", "TalaMud"), 0.85 * core);
shade(-0.45 * param("dark", 1.0) * smooth(0.75, 0.1, r));
