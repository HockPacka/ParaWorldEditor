// Swaps the green meadow textures for the blue ones: clover -> TalaBlueClover, dry grass and tuft -> TalaBlueDry with a little TalaBlueTuft, flat green moss -> TalaBlueShort with TalaBlueFern. Can run again. params: moss (true: also the green moss of flat ground), flat (degrees up to which moss counts as meadow, 24)
let clover = texture("TalaClover") + texture("TalaBlueClover");
let dry = texture("TalaDryGrass") + texture("TalaTuft") + texture("TalaBlueTuft") + texture("TalaBlueDry");
let moss = texture("TalaMossBig") + texture("TalaMoss") + texture("TalaBlueShort") + texture("TalaBlueFern");
let lie = param("flat", 24.0);
let calm = smooth(lie + 6, lie - 4, slope(blur(ground(), 4)));
if param("moss", true) {
    let damp = smooth(0.1, 0.3, noise(x, z, 130, seed + 4));
    let m = smooth(0.02, 0.4, moss) * calm;
    paint("TalaBlueShort", m * (1 - damp));
    tint("#565c66", m * (1 - damp));
    paint("TalaBlueFern", m * damp);
    tint("#565e68", m * damp);
}
let c = smooth(0.02, 0.35, clover);
paint("TalaBlueClover", c);
tint("#565a66", c);
let d = smooth(0.02, 0.35, dry);
paint("TalaBlueDry", d);
tint("#5a5f70", d);
// the bare spots of the tuft texture repeat, so it only stands in small places
let bare = d * smooth(0.34, 0.5, noise(x, z, 46, seed + 9)) * smooth(-0.1, 0.2, noise(x, z, 210, seed + 10));
paint("TalaBlueTuft", bare);
tint("#5a5c68", bare);
soften_edges();