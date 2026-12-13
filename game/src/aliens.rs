//! Alien-Fraktion des Kolonie-Modus: organische Modelle, Laufanimation und die Wellen vom
//! Kartenrand. Die Aliens haben keine Basis und keine Wirtschaft; bei jeder Finsternis kommt eine
//! Welle aus der Gegend, in der sonst VAARs Basis stünde, und greift die Kolonie an.

use crate::components::*;
use crate::models::ModelKit;
use crate::vehicles::{Geo, lin};
use bevy::prelude::*;
use std::f32::consts::PI;

/// Meshes einer Alien-Art
pub struct AlienMeshes {
    pub body: Handle<Mesh>,
    pub glow: Option<Handle<Mesh>>,
    /// Beine (und Arme): Mesh, Gelenk am Körper, Phase im Schrittzyklus, Ausschlag
    pub legs: Vec<(Handle<Mesh>, Vec3, f32, f32)>,
    /// Schritte je Meter
    pub stride: f32,
    /// Auf und Ab des Körpers beim Laufen
    pub bob: f32,
}

/// Bein, das beim Laufen vor- und zurückschwingt
#[derive(Component)]
pub struct Leg {
    pub phase: f32,
    pub swing: f32,
    pub stride: f32,
}

/// Körper, der beim Laufen wippt und beim Angriff nach vorn stößt
#[derive(Component)]
pub struct AlienBody {
    pub bob: f32,
    pub stride: f32,
}

struct Skin {
    hide: Vec3,
    shell: Vec3,
    belly: Vec3,
    bone: Vec3,
}

fn skin(hide: Color) -> Skin {
    Skin {
        hide: lin(hide),
        shell: lin(Color::srgb(0.16, 0.12, 0.19)),
        belly: lin(Color::srgb(0.55, 0.47, 0.38)),
        bone: lin(Color::srgb(0.8, 0.74, 0.6)),
    }
}

/// Ellipsoid (glatt schattiert)
fn blob(g: &mut Geo, c: Vec3, r: Vec3, col: Vec3) {
    let m = Sphere::new(1.0).mesh().ico(2).expect("Kugel");
    g.mesh(m, Transform::from_translation(c).with_scale(r), col);
}

/// Glied von a nach b, Radius ra bei a und rb bei b
fn limb(g: &mut Geo, a: Vec3, b: Vec3, ra: f32, rb: f32, col: Vec3) {
    let d = b - a;
    g.frustum((a + b) * 0.5, ra, rb, d.length(), d, 8, col);
    blob(g, b, Vec3::splat(rb * 1.05), col);
}

/// Stachel von der Basis zur Spitze
fn spike(g: &mut Geo, base: Vec3, tip: Vec3, r: f32, col: Vec3) {
    let d = tip - base;
    g.frustum((base + tip) * 0.5, r, 0.01, d.length(), d, 6, col);
}

/// Haut: fleckig, Bauch hell, Rücken dunkler
fn mottle(g: &mut Geo, s: &Skin, seed: u32) {
    let belly = s.belly;
    g.shade(|p, n, c| {
        let spots = crate::terrain::fbm(p.x * 3.1 + p.y * 2.3, p.z * 3.1 - p.y * 1.7, seed, 3) * 0.5 + 0.5;
        let mut c = c * (0.78 + 0.4 * spots);
        if n.y < -0.25 {
            c = c.lerp(belly, (-n.y - 0.25).min(0.6));
        } else if n.y > 0.6 {
            c *= 0.85;
        }
        c
    });
}

fn finish(g: Geo, meshes: &mut Assets<Mesh>) -> Option<Handle<Mesh>> {
    g.build().map(|m| meshes.add(m))
}

/// Bein als eigenes Mesh, Ursprung im Hüftgelenk; `side` spiegelt nach links/rechts
fn leg_mesh(meshes: &mut Assets<Mesh>, side: f32, knee: Vec3, foot: Vec3, r: [f32; 3], s: &Skin, seed: u32) -> Handle<Mesh> {
    let mut g = Geo::default();
    let m = Vec3::new(side, 1.0, 1.0);
    limb(&mut g, Vec3::ZERO, knee * m, r[0], r[1], s.hide);
    limb(&mut g, knee * m, foot * m, r[1], r[2], s.shell);
    spike(&mut g, foot * m, foot * m + Vec3::new(0.0, -0.12, -0.08), r[2], s.bone);
    mottle(&mut g, s, seed);
    meshes.add(g.build().expect("Bein"))
}

/// Schwärmer: flacher Käferkörper, sechs Beine, Beißzangen
fn build_schwaermer(meshes: &mut Assets<Mesh>) -> AlienMeshes {
    let s = skin(Color::srgb(0.34, 0.26, 0.37));
    let mut g = Geo::default();
    blob(&mut g, Vec3::new(0.0, 0.55, 0.0), Vec3::new(0.42, 0.3, 0.5), s.hide);
    blob(&mut g, Vec3::new(0.0, 0.62, 0.62), Vec3::new(0.5, 0.4, 0.6), s.hide);
    blob(&mut g, Vec3::new(0.0, 0.5, -0.6), Vec3::new(0.3, 0.24, 0.3), s.hide);
    // Rückenpanzer aus überlappenden Platten
    for (i, z) in [0.05, 0.4, 0.75, 1.0].into_iter().enumerate() {
        let w = [0.36, 0.44, 0.42, 0.3][i];
        blob(&mut g, Vec3::new(0.0, 0.82 + 0.06 * (i as f32).min(1.5), z), Vec3::new(w, 0.12, 0.24), s.shell);
    }
    for z in [0.2, 0.55, 0.9] {
        spike(&mut g, Vec3::new(0.0, 0.92, z), Vec3::new(0.0, 1.18, z + 0.15), 0.06, s.bone);
    }
    // Beißzangen
    for side in [-1.0f32, 1.0] {
        limb(&mut g, Vec3::new(side * 0.13, 0.42, -0.78), Vec3::new(side * 0.18, 0.38, -0.98), 0.07, 0.05, s.shell);
        spike(&mut g, Vec3::new(side * 0.18, 0.38, -0.98), Vec3::new(side * 0.05, 0.36, -1.15), 0.05, s.bone);
    }
    mottle(&mut g, &s, 311);
    let mut glow = Geo::default();
    for side in [-1.0f32, 1.0] {
        blob(&mut glow, Vec3::new(side * 0.13, 0.6, -0.82), Vec3::splat(0.06), Vec3::ONE);
        for z in [0.45, 0.7, 0.95] {
            blob(&mut glow, Vec3::new(side * 0.46, 0.6, z), Vec3::splat(0.045), Vec3::ONE);
        }
    }
    let mut legs = Vec::new();
    for (i, z) in [-0.3f32, 0.05, 0.4].into_iter().enumerate() {
        for side in [-1.0f32, 1.0] {
            let m = leg_mesh(meshes, side, Vec3::new(0.45, 0.25, z * 0.3), Vec3::new(0.7, -0.55, z * 0.5), [0.07, 0.055, 0.03], &s, 311);
            // Dreifußgang: Vorder- und Hinterbein einer Seite mit dem mittleren der anderen
            let phase = if (i % 2 == 0) == (side > 0.0) { 0.0 } else { PI };
            legs.push((m, Vec3::new(side * 0.32, 0.55, z), phase, 0.5));
        }
    }
    AlienMeshes { body: finish(g, meshes).expect("Schwärmer"), glow: finish(glow, meshes), legs, stride: 2.6, bob: 0.05 }
}

/// Speier: aufgerichteter Leib, großer Säuresack, langer Hals mit Schlund
fn build_speier(meshes: &mut Assets<Mesh>) -> AlienMeshes {
    let s = skin(Color::srgb(0.3, 0.34, 0.24));
    let mut g = Geo::default();
    blob(&mut g, Vec3::new(0.0, 1.2, 0.0), Vec3::new(0.45, 0.45, 0.55), s.hide);
    blob(&mut g, Vec3::new(0.0, 1.35, 0.85), Vec3::new(0.75, 0.7, 0.85), s.hide);
    limb(&mut g, Vec3::new(0.0, 1.4, -0.35), Vec3::new(0.0, 1.85, -0.95), 0.24, 0.17, s.hide);
    blob(&mut g, Vec3::new(0.0, 1.9, -1.1), Vec3::new(0.28, 0.25, 0.36), s.shell);
    // Schlund: wulstiger Ring nach vorn
    g.frustum(Vec3::new(0.0, 1.9, -1.4), 0.2, 0.14, 0.18, Vec3::NEG_Z, 10, s.bone);
    // Panzerplatten auf dem Rücken und Stacheln am Sack
    for (z, w) in [(-0.1, 0.4), (0.25, 0.45)] {
        blob(&mut g, Vec3::new(0.0, 1.6, z), Vec3::new(w, 0.14, 0.3), s.shell);
    }
    for (x, z) in [(-0.35, 0.6), (0.35, 0.6), (-0.3, 1.1), (0.3, 1.1), (0.0, 0.85)] {
        spike(&mut g, Vec3::new(x, 1.9, z), Vec3::new(x * 1.4, 2.25, z + 0.2), 0.07, s.bone);
    }
    mottle(&mut g, &s, 517);
    let mut glow = Geo::default();
    blob(&mut glow, Vec3::new(0.0, 1.9, -1.47), Vec3::new(0.1, 0.08, 0.04), Vec3::ONE);
    for side in [-1.0f32, 1.0] {
        blob(&mut glow, Vec3::new(side * 0.15, 2.0, -1.3), Vec3::splat(0.05), Vec3::ONE);
    }
    // Säureblasen, die durch die Haut des Sacks leuchten
    for (x, y, z, r) in [(0.55, 1.4, 0.7, 0.13), (-0.6, 1.3, 0.9, 0.11), (0.4, 1.0, 1.2, 0.1), (-0.35, 1.7, 1.15, 0.12), (0.62, 1.55, 1.0, 0.08), (-0.5, 1.05, 0.5, 0.08)] {
        blob(&mut glow, Vec3::new(x, y, z), Vec3::new(r, r * 1.2, r), Vec3::ONE);
    }
    let mut legs = Vec::new();
    for (i, z) in [-0.25f32, 0.45].into_iter().enumerate() {
        for side in [-1.0f32, 1.0] {
            let m = leg_mesh(meshes, side, Vec3::new(0.55, 0.4, 0.0), Vec3::new(0.9, -1.15, z * 0.2), [0.1, 0.075, 0.04], &s, 517);
            let phase = if (i == 0) == (side > 0.0) { 0.0 } else { PI };
            legs.push((m, Vec3::new(side * 0.38, 1.1, z), phase, 0.4));
        }
    }
    AlienMeshes { body: finish(g, meshes).expect("Speier"), glow: finish(glow, meshes), legs, stride: 1.4, bob: 0.08 }
}

/// Koloss: massiger, gebeugter Rumpf, Panzerbuckel mit Stacheln, zwei Keulenarme
fn build_koloss(meshes: &mut Assets<Mesh>) -> AlienMeshes {
    let s = skin(Color::srgb(0.36, 0.25, 0.27));
    let mut g = Geo::default();
    blob(&mut g, Vec3::new(0.0, 2.0, 0.1), Vec3::new(1.1, 0.95, 1.3), s.hide);
    blob(&mut g, Vec3::new(0.0, 2.65, 0.35), Vec3::new(0.95, 0.6, 0.95), s.shell);
    blob(&mut g, Vec3::new(0.0, 1.95, -1.2), Vec3::new(0.42, 0.36, 0.42), s.hide);
    blob(&mut g, Vec3::new(0.0, 2.15, -1.25), Vec3::new(0.46, 0.18, 0.4), s.shell);
    for side in [-1.0f32, 1.0] {
        blob(&mut g, Vec3::new(side * 0.9, 2.55, -0.45), Vec3::new(0.55, 0.35, 0.6), s.shell);
        // Hauer
        spike(&mut g, Vec3::new(side * 0.25, 1.75, -1.5), Vec3::new(side * 0.35, 1.95, -1.85), 0.09, s.bone);
    }
    for (x, z, h) in [(0.0, -0.1, 0.7), (-0.45, 0.25, 0.55), (0.45, 0.25, 0.55), (0.0, 0.55, 0.65), (-0.35, 0.8, 0.45), (0.35, 0.8, 0.45)] {
        spike(&mut g, Vec3::new(x, 3.0, z), Vec3::new(x * 1.3, 3.0 + h, z + 0.25), 0.13, s.bone);
    }
    mottle(&mut g, &s, 733);
    let mut glow = Geo::default();
    for side in [-1.0f32, 1.0] {
        blob(&mut glow, Vec3::new(side * 0.18, 2.02, -1.58), Vec3::splat(0.07), Vec3::ONE);
    }
    // glühende Risse im Panzerbuckel
    for (x, z) in [(0.55, 0.0), (-0.6, 0.4), (0.3, 0.75), (-0.2, -0.2)] {
        blob(&mut glow, Vec3::new(x, 2.95, z), Vec3::new(0.12, 0.05, 0.25), Vec3::ONE);
    }
    let mut legs = Vec::new();
    for side in [-1.0f32, 1.0] {
        // Arme mit Keulenfaust (schwingen gegengleich zu den Beinen)
        let mut a = Geo::default();
        let m = Vec3::new(side, 1.0, 1.0);
        let elbow = Vec3::new(0.35, -0.8, -0.45) * m;
        let fist = Vec3::new(0.25, -1.75, -0.8) * m;
        limb(&mut a, Vec3::ZERO, elbow, 0.34, 0.26, s.hide);
        limb(&mut a, elbow, fist, 0.26, 0.3, s.shell);
        blob(&mut a, fist, Vec3::new(0.45, 0.38, 0.45), s.shell);
        spike(&mut a, fist + Vec3::new(0.0, 0.0, -0.3), fist + Vec3::new(0.0, 0.05, -0.75), 0.12, s.bone);
        mottle(&mut a, &s, 733);
        legs.push((meshes.add(a.build().expect("Arm")), Vec3::new(side * 1.05, 2.3, -0.55), if side > 0.0 { PI } else { 0.0 }, 0.35));
        let leg = leg_mesh(meshes, side, Vec3::new(0.35, -0.7, 0.1), Vec3::new(0.45, -1.42, -0.05), [0.38, 0.3, 0.22], &s, 733);
        legs.push((leg, Vec3::new(side * 0.7, 1.45, 0.75), if side > 0.0 { 0.0 } else { PI }, 0.3));
    }
    AlienMeshes { body: finish(g, meshes).expect("Koloss"), glow: finish(glow, meshes), legs, stride: 0.75, bob: 0.12 }
}

/// Nest: flacher Hügel aus Panzerplatten, Brutknollen rundum, leuchtende Poren und ein Schlund
pub fn build_nest(meshes: &mut Assets<Mesh>) -> (Handle<Mesh>, Handle<Mesh>) {
    let s = skin(Color::srgb(0.33, 0.25, 0.34));
    let mut g = Geo::default();
    blob(&mut g, Vec3::new(0.0, 0.2, 0.0), Vec3::new(2.7, 1.3, 2.5), s.shell);
    blob(&mut g, Vec3::new(0.0, 1.1, 0.0), Vec3::new(1.5, 0.9, 1.4), s.hide);
    // Wulst um den Schlund
    for i in 0..10 {
        let a = i as f32 / 10.0 * std::f32::consts::TAU;
        blob(&mut g, Vec3::new(a.cos() * 0.75, 1.85, a.sin() * 0.75), Vec3::new(0.32, 0.22, 0.32), s.hide);
    }
    // Brutknollen und Stacheln am Rand
    for i in 0..7 {
        let a = i as f32 / 7.0 * std::f32::consts::TAU + 0.4;
        let r = 2.2 + 0.25 * ((i * 3) % 2) as f32;
        let size = 0.55 + 0.2 * ((i * 5) % 3) as f32 / 2.0;
        blob(&mut g, Vec3::new(a.cos() * r, 0.45, a.sin() * r), Vec3::new(size, size * 0.85, size), s.hide);
        let base = Vec3::new(a.cos() * 1.6, 1.0, a.sin() * 1.6);
        spike(&mut g, base, base + Vec3::new(a.cos() * 0.7, 1.1, a.sin() * 0.7), 0.14, s.bone);
    }
    mottle(&mut g, &s, 911);
    let mut glow = Geo::default();
    glow.frustum(Vec3::new(0.0, 1.93, 0.0), 0.55, 0.45, 0.06, Vec3::Y, 16, Vec3::ONE);
    for i in 0..9 {
        let a = i as f32 / 9.0 * std::f32::consts::TAU + 0.2;
        let r = 1.25 + 0.35 * ((i * 7) % 3) as f32 / 2.0;
        let y = 1.4 - 0.35 * (r - 1.25);
        blob(&mut glow, Vec3::new(a.cos() * r, y, a.sin() * r), Vec3::new(0.13, 0.09, 0.13), Vec3::ONE);
    }
    (meshes.add(g.build().expect("Nest")), meshes.add(glow.build().expect("Nest-Glühen")))
}

/// Graber: flacher, gepanzerter Wühler mit Schaufelkopf, zwei Grabklauen und vier Stummelbeinen
fn build_graber(meshes: &mut Assets<Mesh>) -> AlienMeshes {
    // heller, sandfarbener Leib: in der Finsternis sonst kaum zu sehen
    let s = Skin { shell: lin(Color::srgb(0.38, 0.28, 0.2)), ..skin(Color::srgb(0.7, 0.56, 0.38)) };
    let mut g = Geo::default();
    // Leib aus vier Segmenten, nach hinten kleiner
    for (i, z) in [-0.35f32, 0.25, 0.8, 1.25].into_iter().enumerate() {
        let k = 1.0 - i as f32 * 0.18;
        blob(&mut g, Vec3::new(0.0, 0.6 * k + 0.1, z), Vec3::new(0.62 * k, 0.42 * k, 0.4), s.hide);
        // Panzerband über jedem Segment
        blob(&mut g, Vec3::new(0.0, 0.88 * k + 0.12, z + 0.05), Vec3::new(0.58 * k, 0.16, 0.3), s.shell);
    }
    // Schaufelkopf: breite, nach vorn geneigte Platte mit Knochenkante
    blob(&mut g, Vec3::new(0.0, 0.55, -0.85), Vec3::new(0.5, 0.34, 0.38), s.hide);
    blob(&mut g, Vec3::new(0.0, 0.72, -1.05), Vec3::new(0.62, 0.1, 0.42), s.shell);
    for x in [-0.45f32, -0.22, 0.0, 0.22, 0.45] {
        spike(&mut g, Vec3::new(x, 0.62, -1.35), Vec3::new(x * 1.1, 0.48, -1.62), 0.07, s.bone);
    }
    // Rückenstacheln und Schwanzspitze
    for z in [-0.2f32, 0.35, 0.85] {
        spike(&mut g, Vec3::new(0.0, 1.0, z), Vec3::new(0.0, 1.22, z + 0.2), 0.07, s.bone);
    }
    spike(&mut g, Vec3::new(0.0, 0.45, 1.55), Vec3::new(0.0, 0.35, 2.0), 0.14, s.shell);
    mottle(&mut g, &s, 517);
    let mut glow = Geo::default();
    // große Augen, leuchtende Atemporen an den Flanken und Leuchtstreifen auf den Panzerbändern
    for side in [-1.0f32, 1.0] {
        blob(&mut glow, Vec3::new(side * 0.3, 0.62, -1.12), Vec3::splat(0.09), Vec3::ONE);
        for z in [-0.35f32, 0.25, 0.8] {
            blob(&mut glow, Vec3::new(side * 0.56, 0.58, z), Vec3::new(0.05, 0.08, 0.12), Vec3::ONE);
        }
    }
    for (i, z) in [-0.35f32, 0.25, 0.8].into_iter().enumerate() {
        let k = 1.0 - i as f32 * 0.18;
        blob(&mut glow, Vec3::new(0.0, 0.88 * k + 0.27, z + 0.05), Vec3::new(0.32 * k, 0.03, 0.06), Vec3::ONE);
    }
    let mut legs = Vec::new();
    for side in [-1.0f32, 1.0] {
        // Grabklauen: kurze, kräftige Arme mit drei Krallen (schwingen gegengleich)
        let mut a = Geo::default();
        let m = Vec3::new(side, 1.0, 1.0);
        let elbow = Vec3::new(0.3, -0.2, -0.35) * m;
        let hand = Vec3::new(0.35, -0.45, -0.7) * m;
        limb(&mut a, Vec3::ZERO, elbow, 0.18, 0.15, s.hide);
        limb(&mut a, elbow, hand, 0.15, 0.2, s.shell);
        for k in [-1.0f32, 0.0, 1.0] {
            let base = hand + Vec3::new(k * 0.1, -0.02, -0.12);
            spike(&mut a, base, base + Vec3::new(k * 0.06, -0.12, -0.32), 0.06, s.bone);
        }
        mottle(&mut a, &s, 517);
        legs.push((meshes.add(a.build().expect("Grabklaue")), Vec3::new(side * 0.5, 0.55, -0.6), if side > 0.0 { PI } else { 0.0 }, 0.55));
        for (i, z) in [0.2f32, 0.95].into_iter().enumerate() {
            let leg = leg_mesh(meshes, side, Vec3::new(0.3, -0.12, 0.05), Vec3::new(0.45, -0.5, 0.1), [0.12, 0.09, 0.06], &s, 517);
            let phase = if (i == 0) == (side > 0.0) { 0.0 } else { PI };
            legs.push((leg, Vec3::new(side * 0.45, 0.5, z), phase, 0.45));
        }
    }
    AlienMeshes { body: finish(g, meshes).expect("Graber"), glow: finish(glow, meshes), legs, stride: 1.6, bob: 0.04 }
}

pub fn build_all(meshes: &mut Assets<Mesh>) -> [AlienMeshes; 4] {
    [build_schwaermer(meshes), build_speier(meshes), build_koloss(meshes), build_graber(meshes)]
}

/// Modell eines Aliens unter `root` aufbauen
pub fn build_model(c: &mut Commands, k: &ModelKit, root: Entity, kind: UnitKind) {
    let i = UnitKind::ALIENS.iter().position(|a| *a == kind).unwrap_or(0);
    let am = &k.aliens[i];
    let body = c
        .spawn((Transform::default(), Visibility::default(), AlienBody { bob: am.bob, stride: am.stride }))
        .id();
    c.entity(root).add_child(body);
    let mesh = |c: &mut Commands, parent: Entity, m: &Handle<Mesh>, mat: &Handle<StandardMaterial>, tf: Transform| {
        let e = c.spawn((Mesh3d(m.clone()), MeshMaterial3d(mat.clone()), tf)).id();
        c.entity(parent).add_child(e);
        e
    };
    mesh(c, body, &am.body, &k.alien_mat, Transform::default());
    if let Some(g) = &am.glow {
        mesh(c, body, g, &k.alien_glow, Transform::default());
    }
    for (m, hip, phase, swing) in &am.legs {
        let leg = mesh(c, body, m, &k.alien_mat, Transform::from_translation(*hip));
        c.entity(leg).insert(Leg { phase: *phase, swing: *swing, stride: am.stride });
    }
}

/// Beine schwingen mit der gelaufenen Strecke, der Körper wippt und stößt beim Angriff vor
pub fn walk(
    motion: Query<&Motion>,
    mut bodies: Query<(&AlienBody, &ChildOf, &mut Transform), Without<Leg>>,
    mut legs: Query<(&Leg, &ChildOf, &mut Transform), Without<AlienBody>>,
    parents: Query<&ChildOf, With<AlienBody>>,
) {
    for (b, parent, mut t) in &mut bodies {
        let Ok(m) = motion.get(parent.parent()) else { continue };
        let moving = (m.speed.abs() / 2.0).min(1.0);
        t.translation.y = (m.dist * b.stride * PI).sin().abs() * b.bob * moving;
        // Angriff: kurzer Stoß nach vorn (Rückstoß-Wert aus dem Kampf)
        t.translation.z = -m.recoil * 0.35;
    }
    for (l, parent, mut t) in &mut legs {
        let Some(m) = parents.get(parent.parent()).ok().and_then(|p| motion.get(p.parent()).ok()) else { continue };
        let moving = (m.speed.abs() / 2.0).min(1.0);
        t.rotation = Quat::from_rotation_x((m.dist * l.stride * PI + l.phase).sin() * l.swing * moving);
    }
}

// ---------------------------------------------------------------- Nester

/// Alien-Nest: Ausgangspunkt der Wellen. Es wächst mit jeder überstandenen Finsternis.
#[derive(Component)]
pub struct Nest {
    /// Stärke 1..=`NEST_MAX`: bestimmt Wellengröße und Zahl der Wächter
    pub level: f32,
}

/// Schwärmer, der sein Nest bewacht
#[derive(Component)]
pub struct NestGuard(pub Entity);

/// Sichtbarer Teil des Nests: pulsiert und wächst mit der Stärke
#[derive(Component)]
pub struct NestBody;

pub const NEST_HP: f32 = 1400.0;
pub const NEST_RADIUS: f32 = 2.8;
/// Wachstum je überstandener Finsternis und Obergrenze (volle Stärke nach acht Finsternissen,
/// damit die Wellen gleichmäßig wachsen statt ab der vierten sprunghaft)
const NEST_GROWTH: f32 = 0.125;
const NEST_MAX: f32 = 2.0;
/// So weit um ihr Nest greifen Wächter an, so weit verfolgen sie höchstens
const GUARD_ALERT: f32 = 18.0;
const GUARD_LEASH: f32 = 30.0;

/// Zahl der Nester: zwei auf der kleinen, drei auf der mittleren, vier auf der großen Karte
pub fn nest_count() -> usize {
    ((map_scale() * 2.0).round() as usize).clamp(2, 4)
}

/// Plätze der Nester: die Gegend der (fehlenden) VAAR-Basis, dann die Rohstofffelder, die am
/// weitesten von der Kolonie entfernt sind, je ein Stück hinter dem Feld (von der Kolonie aus)
pub fn nest_sites() -> Vec<Vec3> {
    let lim = map_half() - 8.0;
    let mut sites = vec![enemy_hq()];
    let mut fields: Vec<Vec3> = crate::terrain::fields().map(|f| f.0).collect();
    fields.sort_by(|a, b| b.distance(player_hq()).total_cmp(&a.distance(player_hq())));
    for f in fields {
        if sites.len() >= nest_count() {
            break;
        }
        let away = flat(f - player_hq()).normalize_or_zero();
        let p = f + away * 8.0;
        let p = Vec3::new(p.x.clamp(-lim, lim), 0.0, p.z.clamp(-lim, lim));
        if sites.iter().all(|s| s.distance(p) > 28.0) && p.distance(player_hq()) > 60.0 * map_scale() {
            sites.push(p);
        }
    }
    sites
}

/// Ein Nest samt Modell
pub fn spawn_nest(c: &mut Commands, k: &ModelKit, pos: Vec3, level: f32, hp: f32) -> Entity {
    let root = c
        .spawn((
            Transform::from_translation(crate::terrain::on_ground(pos)),
            Visibility::default(),
            ENEMY,
            Health { hp, max: NEST_HP },
            Building { radius: NEST_RADIUS },
            Nest { level },
        ))
        .id();
    let body = c.spawn((Transform::default(), Visibility::default(), NestBody)).id();
    c.entity(root).add_child(body);
    let a = c.spawn((Mesh3d(k.nest.0.clone()), MeshMaterial3d(k.alien_mat.clone()), Transform::default())).id();
    let b = c.spawn((Mesh3d(k.nest.1.clone()), MeshMaterial3d(k.alien_glow.clone()), Transform::default())).id();
    c.entity(body).add_children(&[a, b]);
    root
}

/// Wächter am Nest auffüllen: zwei plus die Stärke des Nests
fn guards_for(level: f32) -> usize {
    2 + level.round() as usize
}

fn spawn_guards(c: &mut Commands, k: &ModelKit, nest: Entity, at: Vec3, n: usize, offset: usize) {
    for i in 0..n {
        let a = (i + offset) as f32 * 2.399;
        let pos = at + Vec3::new(a.cos(), 0.0, a.sin()) * (NEST_RADIUS + 2.5 + (i % 2) as f32 * 1.5);
        let e = crate::world::spawn_unit(c, k, ENEMY, UnitKind::Schwaermer, pos);
        c.entity(e).insert(NestGuard(nest));
    }
}

/// Ein Nest samt Wächtern (Laden eines Spielstands)
pub fn spawn_nest_with_guards(c: &mut Commands, k: &ModelKit, pos: Vec3, level: f32, hp: f32) {
    let nest = spawn_nest(c, k, pos, level, hp);
    spawn_guards(c, k, nest, pos, guards_for(level), 0);
}

/// Stärke der Nester zu Beginn: 1, im Testmodus (`?welle=N`) so gewachsen, als wären die
/// N - 1 Finsternisse davor schon vorbei
pub fn start_level(welle: u32) -> f32 {
    (1.0 + welle.saturating_sub(1) as f32 * NEST_GROWTH).min(NEST_MAX)
}

/// Zu Beginn der Partie gegen die Aliens: Nester mit Wächtern
pub fn spawn_nests(c: &mut Commands, k: &ModelKit, level: f32) {
    for p in nest_sites() {
        let nest = spawn_nest(c, k, p, level, NEST_HP);
        spawn_guards(c, k, nest, p, guards_for(level), 0);
    }
}

/// Faktor auf die Wellengröße: ohne Nester ein Viertel (Reste vom Kartenrand), mit allen Nestern
/// in Grundstärke voll, gewachsene Nester darüber hinaus
pub fn hive_factor(levels: &[f32]) -> f32 {
    (0.25 + 0.75 * levels.iter().sum::<f32>() / nest_count() as f32).min(1.75)
}

/// Faktor auf die Wellengröße je Schwierigkeit, damit schon die ersten Wellen sich unterscheiden
/// (abgestimmt mit `colony_balance` in sim_tests.rs)
pub fn difficulty_factor(d: crate::frame::Difficulty) -> f32 {
    match d {
        crate::frame::Difficulty::Leicht => 0.8,
        crate::frame::Difficulty::Normal => 1.0,
        crate::frame::Difficulty::Schwer => 1.25,
    }
}

/// Nester pulsieren und wachsen sichtbar mit ihrer Stärke
pub fn pulse_nests(time: Res<Time>, nests: Query<&Nest>, mut bodies: Query<(&ChildOf, &mut Transform), With<NestBody>>) {
    let t = time.elapsed_secs();
    for (parent, mut tf) in &mut bodies {
        let Ok(n) = nests.get(parent.parent()) else { continue };
        let size = 0.75 + 0.25 * n.level;
        let beat = 1.0 + 0.03 * (t * 2.2 + parent.parent().index_u32() as f32).sin();
        tf.scale = Vec3::new(size * beat, size / beat, size * beat);
    }
}

// ---------------------------------------------------------------- Wellen

/// So weit sieht und wittert ein Alien seine Beute
const HUNT: f32 = 22.0;
/// Höchstens so viele Aliens in einer Welle (Leistung im Browser)
const MAX_WAVE: usize = 30;

/// Zusammensetzung der Welle `n`: (Schwärmer, Speier, Kolosse). Die Größe folgt der
/// Wellengröße der Kolonie (je Schwierigkeit), in Kosten gerechnet: ein Panzer = 100.
pub fn wave_mix(n: u32, size: usize) -> (usize, usize, usize) {
    let value = |k: UnitKind| (k.cost()[0] + k.cost()[1]) as f32;
    let mut budget = size as f32 * 100.0;
    let koloss = if n >= 3 { ((budget * 0.35) / value(UnitKind::Koloss)).floor().max(1.0) } else { 0.0 };
    budget -= koloss * value(UnitKind::Koloss);
    let speier = if n >= 2 { (budget * 0.35 / value(UnitKind::Speier)).floor() } else { 0.0 };
    budget -= speier * value(UnitKind::Speier);
    let swarm = (budget / value(UnitKind::Schwaermer)).floor().max(3.0);
    let (k, s) = (koloss as usize, speier as usize);
    (((swarm as usize).min(MAX_WAVE - k - s)), s, k)
}

/// Woher die Welle kommt: aus den lebenden Nestern (ein Stück vor dem Nest, zur Kolonie hin);
/// gibt es keine mehr, aus der Gegend der fehlenden VAAR-Basis
pub fn spawn_points(nests: &[Vec3]) -> Vec<Vec3> {
    if nests.is_empty() {
        return vec![enemy_hq()];
    }
    nests.iter().map(|n| *n + flat(player_hq() - *n).normalize_or_zero() * (NEST_RADIUS + 3.0)).collect()
}

/// Bei jeder Finsternis eine Welle aus den Nestern; sie jagen, was sie wittern, sonst ziehen sie
/// zum nächsten Gebäude der Kolonie. Ist die Welle tot, ist `AiState.wave` wieder leer (Sieg und
/// Speichern hängen daran). Nach jeder Finsternis wachsen die Nester und füllen ihre Wächter auf.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn alien_waves(
    mut commands: Commands,
    time: Res<Time>,
    eclipse: Res<crate::halkyon::Eclipse>,
    mut ai: ResMut<crate::ai::AiState>,
    outcome: Res<Outcome>,
    kit: Option<Res<ModelKit>>,
    snap: Res<crate::units::Snapshot>,
    (colony, cfg): (Option<Res<crate::colony::Colony>>, Option<Res<crate::frame::MatchConfig>>),
    mut nests: Query<(Entity, &Transform, &mut Nest)>,
    guards: Query<(Entity, &NestGuard, &Transform, Has<AttackTarget>, Has<MoveTo>)>,
    (busy, alive, under): (Query<(), With<AttackTarget>>, Query<(), With<Unit>>, Query<(), With<Burrowed>>),
    mut state: Local<(Option<(u32, u32)>, f32)>,
) {
    let (seen, tick) = &mut *state;
    if !ai.aliens || *outcome != Outcome::Running {
        return;
    }
    let Some(kit) = kit else { return };
    let clock = eclipse.clock;
    let (begun, finished) = (crate::halkyon::begun(clock), crate::halkyon::finished(clock));
    // nach dem Laden: schon begonnene oder vorbeie Finsternisse nicht noch einmal auswerten
    let (last_begun, last_finished) = seen.get_or_insert((begun, finished));
    let goal = colony.as_deref().map_or(crate::colony::GOAL, |c| c.goal);
    if begun > *last_begun && crate::halkyon::until_next(clock) == 0.0 && begun <= goal {
        *last_begun = begun;
        let levels: Vec<f32> = nests.iter().map(|(_, _, n)| n.level).collect();
        let k = cfg.as_deref().map_or(1.0, |c| difficulty_factor(c.difficulty));
        let size = ((crate::colony::wave_size(begun, &ai.pace) as f32 * hive_factor(&levels) * k).round() as usize).max(1);
        let (swarm, speier, koloss) = wave_mix(begun, size);
        // Graber ersetzen einen Teil der Schwärmer (einer wiegt etwa zwei auf)
        let graber = graber_count(begun, size);
        let swarm = swarm.saturating_sub(2 * graber).max(3);
        let targets = dig_targets(&snap);
        let kinds = std::iter::repeat_n(UnitKind::Graber, if targets.is_empty() { 0 } else { graber })
            .chain(std::iter::repeat_n(UnitKind::Koloss, koloss))
            .chain(std::iter::repeat_n(UnitKind::Speier, speier))
            .chain(std::iter::repeat_n(UnitKind::Schwaermer, swarm));
        let homes: Vec<Vec3> = nests.iter().map(|(_, t, _)| t.translation).collect();
        let points = spawn_points(&homes);
        let mut members = Vec::new();
        for (i, kind) in kinds.enumerate() {
            // abwechselnd auf die Ausgänge verteilt, je Ausgang in einer Spirale
            let p = points[i % points.len()];
            let j = (i / points.len()) as f32;
            let a = j * 2.399;
            let pos = p + Vec3::new(a.cos(), 0.0, a.sin()) * (2.0 + 1.5 * j.sqrt());
            let e = crate::world::spawn_unit(&mut commands, &kit, ENEMY, kind, pos);
            if kind == UnitKind::Graber {
                // gräbt sich sofort ein; jeder nimmt sich ein anderes Gebäude vor, die inneren zuerst
                commands.entity(e).insert((Burrowed { target: targets[i % targets.len()].0 }, Visibility::Hidden));
            }
            members.push(e);
        }
        let start_value = members.len() as f32;
        ai.wave = Some(crate::ai::Wave { members, phase: crate::ai::WavePhase::Advance, target: player_hq(), start_value, timer: 0.0 });
        // die neuen Aliens gibt es erst nach diesem Takt: Befehle beim nächsten Mal
        *tick = 0.2;
        return;
    }
    if finished > *last_finished {
        *last_finished = finished;
        // Finsternis vorbei: Nester wachsen und füllen ihre Wächter auf
        for (e, t, mut n) in &mut nests {
            n.level = (n.level + NEST_GROWTH).min(NEST_MAX);
            let have = guards.iter().filter(|g| g.1.0 == e).count();
            let want = guards_for(n.level);
            if want > have {
                spawn_guards(&mut commands, &kit, e, t.translation, want - have, have);
            }
        }
    }
    *tick -= time.delta_secs();
    if *tick > 0.0 {
        return;
    }
    *tick = 1.0;
    // Ziele der Kolonie: Gebäude (fürs Weiterziehen) und alles, was sich wittern lässt
    let prey: Vec<(Entity, Vec3, bool)> = snap.iter().filter(|(_, s)| s.team == PLAYER && !s.wall).map(|(e, s)| (*e, s.pos, s.is_building)).collect();
    let nearest = |at: Vec3, within: f32, buildings: bool| {
        prey.iter()
            .filter(|p| p.1.distance(at) < within && (!buildings || p.2))
            .min_by(|a, b| a.1.distance(at).total_cmp(&b.1.distance(at)))
            .copied()
    };
    // Wächter: greifen an, was ihrem Nest zu nahe kommt, und kehren zurück, wenn sie zu weit weg sind
    for (e, guard, t, fighting, walking) in &guards {
        let me = t.translation;
        let Ok((_, home, _)) = nests.get(guard.0) else {
            // Nest zerstört: der Wächter zieht auf eigene Faust los
            commands.entity(e).remove::<NestGuard>();
            if let Some((_, pos, _)) = nearest(me, f32::MAX, true) {
                commands.entity(e).insert((MoveTo(pos), AttackMove));
            }
            continue;
        };
        let home = home.translation;
        if fighting {
            if flat(me).distance(flat(home)) > GUARD_LEASH {
                commands.entity(e).remove::<(AttackTarget, AttackMove)>().insert(MoveTo(home + flat(me - home).normalize_or_zero() * (NEST_RADIUS + 3.0)));
            }
            continue;
        }
        if let Some((target, _, _)) = nearest(home, GUARD_ALERT, false) {
            commands.entity(e).remove::<MoveTo>().insert(AttackTarget(target));
        } else if !walking && flat(me).distance(flat(home)) > NEST_RADIUS + 6.0 {
            commands.entity(e).insert(MoveTo(home + flat(me - home).normalize_or_zero() * (NEST_RADIUS + 3.0)));
        }
    }
    let Some(w) = &mut ai.wave else { return };
    w.members.retain(|e| alive.contains(*e));
    if w.members.is_empty() {
        ai.wave = None;
        return;
    }
    for &e in &w.members {
        if busy.contains(e) || under.contains(e) {
            continue;
        }
        let Some(me) = snap.get(&e).map(|s| s.pos) else { continue };
        if let Some((t, _, _)) = nearest(me, HUNT, false) {
            commands.entity(e).insert(AttackTarget(t));
        } else if let Some((_, pos, _)) = nearest(me, f32::MAX, true) {
            commands.entity(e).insert((MoveTo(pos), AttackMove));
        }
    }
}

// ---------------------------------------------------------------- Graber

/// Graber unter der Erde: unsichtbar, nicht angreifbar, zieht unter Mauern hindurch zum Ziel
#[derive(Component)]
pub struct Burrowed {
    pub target: Entity,
}

/// Eingegrabener Graber in Reichweite eines eigenen Radars: Staubspur und Punkt auf der Minikarte
#[derive(Component)]
pub struct Detected;

/// Tempo unter der Erde (m/s)
pub const DIG_SPEED: f32 = 4.5;
/// So nah am Gebäuderand taucht er auf
const SURFACE_GAP: f32 = 1.5;

/// Graber in Welle `n` mit `size` (ab der vierten Finsternis, höchstens vier)
pub fn graber_count(n: u32, size: usize) -> usize {
    if n < 4 { 0 } else { (size / 8).clamp(1, 4) }
}

/// Ziel eines Grabers: die Gebäude der Kolonie von innen nach außen (nah am HQ zuerst, hinter den Mauern)
pub fn dig_targets(snap: &crate::units::Snapshot) -> Vec<(Entity, Vec3)> {
    let mut list: Vec<(Entity, Vec3)> = snap.iter().filter(|(_, s)| s.team == PLAYER && s.is_building && !s.wall).map(|(e, s)| (*e, s.pos)).collect();
    list.sort_by(|a, b| flat(a.1 - player_hq()).length().total_cmp(&flat(b.1 - player_hq()).length()));
    list
}

/// Eingegrabene Graber ziehen geradeaus zum Ziel und tauchen am Gebäuderand auf. Fällt das Ziel,
/// suchen sie das nächste Gebäude. Ein fertiges eigenes Radar ortet sie (Staub, Minikarte).
#[allow(clippy::type_complexity)]
pub fn dig(
    mut commands: Commands,
    time: Res<Time>,
    snap: Res<crate::units::Snapshot>,
    mut q: Query<(Entity, &mut Transform, &mut Heading, &mut Burrowed, Has<Detected>)>,
    radars: Query<(&Transform, &Team, &Structure), (Without<Construction>, Without<Burrowed>)>,
    mut fx: MessageWriter<crate::fx::FxEvent>,
    mut puff: Local<f32>,
) {
    let dt = time.delta_secs();
    *puff -= dt;
    let dust = *puff <= 0.0;
    if dust {
        *puff = 0.25;
    }
    let eyes: Vec<Vec3> = radars.iter().filter(|(_, team, s)| **team == PLAYER && s.0 == BuildingKind::Radar).map(|(t, _, _)| t.translation).collect();
    for (e, mut t, mut heading, mut b, detected) in &mut q {
        let me = t.translation;
        // Ziel weg: das nächste Gebäude der Kolonie
        if snap.get(&b.target).is_none_or(|s| !s.is_building) {
            match dig_targets(&snap).into_iter().min_by(|x, y| flat(x.1 - me).length().total_cmp(&flat(y.1 - me).length())) {
                Some((next, _)) => b.target = next,
                None => {
                    surface(&mut commands, e, me, None, &mut fx);
                    continue;
                }
            }
        }
        let Some(goal) = snap.get(&b.target) else { continue };
        let to = flat(goal.pos - me);
        let d = to.length();
        if d < goal.radius + SURFACE_GAP + 1.1 {
            surface(&mut commands, e, me, Some(b.target), &mut fx);
            continue;
        }
        let dir = to / d.max(1e-3);
        t.translation = crate::terrain::on_ground(me + dir * (DIG_SPEED * dt).min(d));
        *heading = Heading::from_dir(dir);
        t.rotation = Quat::from_rotation_y(heading.0);
        let seen = eyes.iter().any(|r| flat(*r - me).length() < crate::fog::RADAR_SIGHT);
        if seen && !detected {
            commands.entity(e).insert(Detected);
        } else if !seen && detected {
            commands.entity(e).remove::<Detected>();
        }
        if seen && dust {
            fx.write(crate::fx::FxEvent::Dust { pos: t.translation, size: 1.3 });
        }
    }
}

fn surface(c: &mut Commands, e: Entity, at: Vec3, target: Option<Entity>, fx: &mut MessageWriter<crate::fx::FxEvent>) {
    c.entity(e).remove::<(Burrowed, Detected)>();
    if let Some(t) = target {
        c.entity(e).insert(AttackTarget(t));
    }
    fx.write(crate::fx::FxEvent::Emerge(at));
}

/// Aliens haben keinen Turm: im Kampf dreht sich der ganze Körper zur Beute
pub fn face_prey(time: Res<Time>, snap: Res<crate::units::Snapshot>, mut q: Query<(&Unit, &Transform, &mut Heading, &AttackTarget)>) {
    let step = 4.0 * time.delta_secs();
    for (u, t, mut heading, atk) in &mut q {
        if !u.kind.is_alien() {
            continue;
        }
        let Some(tgt) = snap.get(&atk.0) else { continue };
        let to = flat(tgt.pos - t.translation);
        if to.length_squared() > 0.01 {
            let want = Heading::from_dir(to).0;
            heading.0 += crate::units::angle_diff(heading.0, want).clamp(-step, step);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waves_grow_and_bring_new_kinds() {
        let pace = crate::ai::AiPace::default();
        let mixes: Vec<_> = (1..=crate::colony::GOAL).map(|n| wave_mix(n, crate::colony::wave_size(n, &pace))).collect();
        assert_eq!((mixes[0].1, mixes[0].2), (0, 0), "erste Welle: nur Schwärmer");
        assert!(mixes[1].1 > 0, "ab der zweiten Welle Speier");
        assert!(mixes[2].2 > 0, "ab der dritten Welle ein Koloss");
        assert!(mixes.iter().all(|(a, b, c)| a + b + c <= MAX_WAVE));
        let value = |m: &(usize, usize, usize)| m.0 * 40 + m.1 * 120 + m.2 * 400;
        assert!(value(&mixes[9]) > 2 * value(&mixes[0]), "{mixes:?}");
        assert_eq!(spawn_points(&[]), vec![enemy_hq()], "ohne Nester vom Kartenrand");
        assert_eq!(spawn_points(&[enemy_hq(), Vec3::ZERO]).len(), 2);
        assert!((hive_factor(&vec![1.0; nest_count()]) - 1.0).abs() < 1e-5, "alle Nester in Grundstärke: volle Wellen");
        assert!((hive_factor(&[]) - 0.25).abs() < 1e-5, "ohne Nester: Reste");
        assert!(hive_factor(&vec![2.0; nest_count()]) > 1.5, "gewachsene Nester: größere Wellen");
    }

    #[test]
    fn test_mode_nests_are_grown() {
        assert_eq!(start_level(0), 1.0, "ohne Testmodus: Grundstärke");
        assert_eq!(start_level(1), 1.0);
        assert!((start_level(4) - (1.0 + 3.0 * NEST_GROWTH)).abs() < 1e-5, "drei Finsternisse gewachsen");
        assert_eq!(start_level(10), (1.0 + 9.0 * NEST_GROWTH).min(NEST_MAX));
        assert!(guards_for(start_level(10)) > guards_for(start_level(1)), "mehr Wächter");
    }

    #[test]
    fn models_exist_for_every_alien() {
        let mut meshes = Assets::<Mesh>::default();
        let all = build_all(&mut meshes);
        assert!(all.iter().all(|a| a.glow.is_some() && a.legs.len() >= 4));
    }
}
