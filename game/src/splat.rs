//! Gelände-Material: vier echte Bodentexturen (CC0, ambientCG) als Texture-Arrays.
//!
//! Die Mischgewichte (Erde, Geröll, Fels, Gras) stehen pro Vertex in der Vertexfarbe.
//! Der Shader mischt die Schichten höhenbasiert, legt Fels dreiplanar auf steile Flanken
//! und bricht die Kachelung mit einer zweiten, gedrehten Abtastung auf.

use crate::terrain;
use bevy::asset::{AssetLoadFailedEvent, AssetPath, RenderAssetUsages};
use bevy::platform::collections::HashMap;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, Extent3d, TextureDimension, TextureFormat};
use bevy::shader::ShaderRef;

pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, TerrainExt>;

const SHADER: &str = "shaders/terrain.wesl";
/// Reihenfolge der Schichten im Array (und der Gewichte in der Vertexfarbe)
const LAYERS: [&str; 4] = ["dirt", "gravel", "rock", "grass"];

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct TerrainExt {
    /// x: Kachelung Boden (1/m), y: Makro-Variation, z: Normalstärke, w: Kachelung Fels
    #[uniform(100)]
    pub params: Vec4,
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub albedo: Handle<Image>,
    #[texture(103, dimension = "2d_array")]
    pub normal: Handle<Image>,
    #[texture(104, dimension = "2d_array")]
    pub arm: Handle<Image>,
    /// Nebel des Krieges (fog.rs)
    #[texture(105)]
    #[sampler(106)]
    pub fog: Handle<Image>,
}

impl MaterialExtension for TerrainExt {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
}

/// Die geladenen Einzelbilder, bis daraus die Arrays gebaut sind
#[derive(Resource)]
pub struct PendingTerrain {
    color: Vec<Handle<Image>>,
    normal: Vec<Handle<Image>>,
    rough: Vec<Handle<Image>>,
    ao: Vec<Handle<Image>>,
    retries: Retries,
    /// Wie viele Bilder schon da sind und seit wann (Sekunden Echtzeit): Kommt lange nichts mehr
    /// an, kommt das Ersatzgelände (eine hängende Anfrage meldet sich nie als fehlgeschlagen)
    loaded: usize,
    progress_at: Option<f32>,
}

/// So oft wird ein fehlgeschlagenes Bild neu angefordert, bevor das Ersatzgelände kommt:
/// Ein einzelner Aussetzer im Netz soll nicht die ganze Bodentextur kosten.
pub const MAX_RETRIES: u32 = 3;
/// Wartezeit vor dem n-ten neuen Versuch: n mal so lang (in Tests kurz)
pub const RETRY_GAP: f32 = if cfg!(test) { 0.05 } else { 1.5 };

/// So lange darf das Laden der Geländebilder ohne jeden Fortschritt stehen
pub const STALL_LIMIT: f32 = if cfg!(test) { 0.5 } else { 60.0 };

/// Pfade der fehlgeschlagenen Dateien, ohne die gerade neu angeforderten, jeder nur einmal
/// (manche Klänge teilen sich eine Datei)
fn still_failed<'a, A: Asset>(server: &AssetServer, handles: impl Iterator<Item = &'a Handle<A>>, waiting: &[AssetPath<'static>]) -> Vec<AssetPath<'static>> {
    let mut out: Vec<AssetPath<'static>> = Vec::new();
    for p in handles.filter(|h| server.load_state(*h).is_failed()).filter_map(|h| h.path().cloned()) {
        if !waiting.contains(&p) && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Neu anfordern fehlgeschlagener Dateien. Jede Datei hat ihr eigenes Budget von `MAX_RETRIES`
/// Versuchen: Eine später ausfallende Datei bekommt ihre Versuche auch dann, wenn eine andere
/// schon aufgegeben ist.
#[derive(Default)]
pub struct Retries {
    attempts: HashMap<AssetPath<'static>, u32>,
    /// Wann der nächste Versuch fällig ist (Sekunden Echtzeit)
    next_try: f32,
    /// Neu angeforderte Dateien, deren Ergebnis noch aussteht: Bevy meldet sie bis dahin weiter
    /// als fehlgeschlagen, sie dürfen also nicht gleich noch einmal zählen
    waiting: Vec<AssetPath<'static>>,
    /// Endgültig aufgegeben
    given_up: Vec<AssetPath<'static>>,
}

impl Retries {
    /// Bevy meldet einen Fehlschlag: die Datei ist nicht mehr unterwegs
    pub fn settled(&mut self, path: &AssetPath) {
        self.waiting.retain(|w| w != path);
    }

    /// Fehlgeschlagene Dateien neu anfordern, sobald es Zeit ist. Gibt zurück, wie viele neu
    /// angefordert und welche eben endgültig aufgegeben wurden.
    pub fn step<'a, A: Asset>(&mut self, server: &AssetServer, handles: impl Iterator<Item = &'a Handle<A>>, now: f32) -> (usize, Vec<AssetPath<'static>>) {
        let failed = still_failed(server, handles, &self.waiting);
        let tries = |p: &AssetPath<'static>| self.attempts.get(p).copied().unwrap_or(0);
        let (spent, open): (Vec<_>, Vec<_>) = failed.into_iter().partition(|p| tries(p) >= MAX_RETRIES);
        let gone: Vec<_> = spent.into_iter().filter(|p| !self.given_up.contains(p)).collect();
        self.given_up.extend(gone.iter().cloned());
        if open.is_empty() || now < self.next_try {
            return (0, gone);
        }
        let mut worst = 0;
        for path in &open {
            let n = self.attempts.entry(path.clone()).or_default();
            *n += 1;
            worst = worst.max(*n);
            // Bevy behält beim Neuladen die Einstellungen der Datei (bei Bildern linear statt sRGB)
            server.reload(path.clone());
            self.waiting.push(path.clone());
        }
        // Pause vor dem nächsten Versuch: n mal so lang, damit der Server nicht bestürmt wird
        self.next_try = now + RETRY_GAP * worst as f32;
        (open.len(), gone)
    }

    pub fn gave_up(&self) -> bool {
        !self.given_up.is_empty()
    }
}

pub fn load_terrain_textures(mut commands: Commands, server: Res<AssetServer>) {
    let linear = |name: &str| {
        server
            .load_builder()
            .with_settings(|s: &mut ImageLoaderSettings| s.is_srgb = false)
            .load(format!("terrain/{name}.jpg"))
    };
    commands.insert_resource(PendingTerrain {
        color: LAYERS.iter().map(|l| server.load(format!("terrain/{l}_color.jpg"))).collect(),
        normal: LAYERS.iter().map(|l| linear(&format!("{l}_normal"))).collect(),
        rough: LAYERS.iter().map(|l| linear(&format!("{l}_rough"))).collect(),
        ao: LAYERS.iter().map(|l| linear(&format!("{l}_ao"))).collect(),
        retries: Retries::default(),
        loaded: 0,
        progress_at: None,
    });
}

/// Sobald alle Bilder da sind: Arrays bauen und das Gelände erzeugen.
/// Fehlt etwas, kommt das alte, rein prozedurale Gelände.
pub fn finish_terrain(
    mut commands: Commands,
    pending: Option<ResMut<PendingTerrain>>,
    server: Res<AssetServer>,
    time: Res<Time<Real>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut terrain_mats: ResMut<Assets<TerrainMaterial>>,
    mut std_mats: ResMut<Assets<StandardMaterial>>,
    mut failures: MessageReader<AssetLoadFailedEvent<Image>>,
) {
    let Some(mut p) = pending else {
        failures.clear();
        return;
    };
    for f in failures.read() {
        p.retries.settled(&f.path);
    }
    let now = time.elapsed_secs();
    let PendingTerrain { color, normal, rough, ao, retries, .. } = &mut *p;
    let (again, _) = retries.step(&server, color.iter().chain(&*normal).chain(&*rough).chain(&*ao), now);
    if again > 0 {
        warn!("Geländetexturen: {again} Bild(er) nicht geladen, neuer Versuch");
    }
    let loaded = p.color.iter().chain(&p.normal).chain(&p.rough).chain(&p.ao).filter(|h| images.contains(*h)).count();
    if loaded != p.loaded || p.progress_at.is_none() {
        p.loaded = loaded;
        p.progress_at = Some(now);
    }
    let stalled = p.progress_at.is_some_and(|t| now - t > STALL_LIMIT);
    if p.retries.gave_up() || stalled {
        warn!("Geländetexturen fehlen{}, nutze prozedurales Gelände", if stalled { " (keine Antwort)" } else { "" });
        commands.remove_resource::<PendingTerrain>();
        spawn_fallback(&mut commands, &mut meshes, &mut images, &mut std_mats);
        return;
    }
    let all = || p.color.iter().chain(&p.normal).chain(&p.rough).chain(&p.ao);
    if !all().all(|h| images.contains(h)) {
        return;
    }

    let pixels = |h: &Handle<Image>| -> (u32, Vec<u8>) {
        let img = images.get(h).expect("geladen");
        let size = img.texture_descriptor.size.width;
        (size, to_rgba(img))
    };
    let color: Vec<_> = p.color.iter().map(pixels).collect();
    let normal: Vec<_> = p.normal.iter().map(pixels).collect();
    // ARM-Packung: R = Umgebungsverdeckung, G = Rauheit
    let arm: Vec<_> = p
        .rough
        .iter()
        .zip(&p.ao)
        .map(|(r, a)| {
            let (size, r) = pixels(r);
            let (_, a) = pixels(a);
            let mut out = vec![255u8; r.len()];
            for i in 0..r.len() / 4 {
                out[i * 4] = a[i * 4];
                out[i * 4 + 1] = r[i * 4];
                out[i * 4 + 2] = 0;
            }
            (size, out)
        })
        .collect();

    let ext = TerrainExt {
        params: Vec4::new(1.0 / 4.0, 1.0 / 70.0, 1.8, 1.0 / 7.0),
        albedo: images.add(array_image(&color, TextureFormat::Rgba8UnormSrgb)),
        normal: images.add(array_image(&normal, TextureFormat::Rgba8Unorm)),
        arm: images.add(array_image(&arm, TextureFormat::Rgba8Unorm)),
        fog: crate::fog::FOG_TEXTURE,
    };
    let mat = terrain_mats.add(ExtendedMaterial {
        base: StandardMaterial { perceptual_roughness: 0.9, reflectance: 0.3, ..default() },
        extension: ext,
    });
    commands.spawn((Mesh3d(meshes.add(terrain::build_mesh())), MeshMaterial3d(mat), Transform::default(), NotShadowCaster));
    commands.remove_resource::<PendingTerrain>();
}

fn spawn_fallback(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
    mats: &mut Assets<StandardMaterial>,
) {
    let (albedo, normal_map) = terrain::build_textures();
    let mut mesh = terrain::build_mesh();
    // die Vertexfarben sind hier Mischgewichte, keine Farben
    mesh.remove_attribute(Mesh::ATTRIBUTE_COLOR);
    if let Err(e) = mesh.generate_tangents() {
        warn!("Tangenten für das Gelände fehlgeschlagen: {e:?}");
    }
    commands.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(mats.add(StandardMaterial {
            base_color: Color::srgb(0.50, 0.46, 0.39),
            base_color_texture: Some(images.add(albedo)),
            normal_map_texture: Some(images.add(normal_map)),
            perceptual_roughness: 0.96,
            reflectance: 0.25,
            ..default()
        })),
        Transform::default(),
        NotShadowCaster,
    ));
}

/// Pixel eines geladenen Bildes als RGBA8 (Graustufen werden aufgefächert)
fn to_rgba(img: &Image) -> Vec<u8> {
    let data = img.data.as_deref().unwrap_or(&[]);
    let px = (img.texture_descriptor.size.width * img.texture_descriptor.size.height) as usize;
    match data.len() / px.max(1) {
        4 => data.to_vec(),
        1 => data.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        2 => data.chunks(2).flat_map(|c| [c[0], c[0], c[0], 255]).collect(),
        n => {
            warn!("Unerwartetes Pixelformat ({n} Byte pro Pixel)");
            vec![128; px * 4]
        }
    }
}

/// Baut ein 2D-Texture-Array mit vollständiger Mipmap-Kette (Schicht für Schicht).
fn array_image(layers: &[(u32, Vec<u8>)], format: TextureFormat) -> Image {
    let size = layers.iter().map(|l| l.0).min().unwrap_or(1);
    let mut data = Vec::new();
    let mut mips = 0;
    for (s, px) in layers {
        // Größere Schichten notfalls auf die kleinste herunterrechnen
        let mut level = px.clone();
        let mut cur = *s;
        while cur > size {
            level = downsample(&level, cur);
            cur /= 2;
        }
        mips = 0;
        loop {
            data.extend_from_slice(&level);
            mips += 1;
            if cur == 1 {
                break;
            }
            level = downsample(&level, cur);
            cur /= 2;
        }
    }
    let mut image = Image::new_uninit(
        Extent3d { width: size, height: size, depth_or_array_layers: layers.len() as u32 },
        TextureDimension::D2,
        format,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = mips;
    image.data = Some(data);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 8,
        ..default()
    });
    image
}

fn downsample(px: &[u8], size: u32) -> Vec<u8> {
    let s = size as usize;
    let n = s / 2;
    let mut out = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            for k in 0..4 {
                let at = |dx: usize, dy: usize| px[((y * 2 + dy) * s + x * 2 + dx) * 4 + k] as u32;
                out[(y * n + x) * 4 + k] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[derive(Resource, Default)]
    struct Probe(Retries, Vec<Handle<Image>>);

    fn probe(mut p: ResMut<Probe>, server: Res<AssetServer>, time: Res<Time<Real>>, mut failures: MessageReader<AssetLoadFailedEvent<Image>>) {
        for f in failures.read() {
            p.0.settled(&f.path);
        }
        let Probe(retries, handles) = &mut *p;
        retries.step(&server, handles.iter(), time.elapsed_secs());
    }

    /// Hängt das Laden (keine Antwort, kein Fehler), kommt nach `STALL_LIMIT` das Ersatzgelände
    #[test]
    fn stalled_terrain_falls_back() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::image::ImagePlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<TerrainMaterial>()
            .add_systems(Update, finish_terrain);
        // Echtzeituhr anlaufen lassen (ihr erster Schritt enthält die Startzeit der App)
        for _ in 0..3 {
            app.update();
        }
        // Griffe, die nie geladen werden und nie fehlschlagen
        // (nicht Handle::default(): dort liegt das Standardbild)
        let never = || vec![bevy::asset::uuid_handle!("6b1f0d5e-2c7a-4e8b-9f3d-1a2b3c4d5e6f"); LAYERS.len()];
        app.insert_resource(PendingTerrain {
            color: never(),
            normal: never(),
            rough: never(),
            ao: never(),
            retries: Retries::default(),
            loaded: 0,
            progress_at: None,
        });
        let start = std::time::Instant::now();
        app.update();
        std::thread::sleep(std::time::Duration::from_secs_f32(STALL_LIMIT * 0.5));
        app.update();
        assert!(app.world().contains_resource::<PendingTerrain>(), "zu früh aufgegeben");
        while start.elapsed().as_secs_f32() < STALL_LIMIT * 4.0 {
            app.update();
            if !app.world().contains_resource::<PendingTerrain>() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("hängendes Laden ohne Ersatzgelände");
    }

    /// Mehrere Griffe auf dieselbe Datei (manche Klänge teilen sich eine) verbrauchen je Runde nur
    /// einen Versuch und fordern die Datei nur einmal neu an (Nachprüfung N01)
    #[test]
    fn duplicate_handles_count_as_one_retry() {
        let dir = std::env::temp_dir().join(format!("ferrum-dup-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
            bevy::image::ImagePlugin::default(),
        ))
        .register_asset_loader(bevy::image::ImageLoader::new(bevy::image::CompressedImageFormats::empty()));
        let server = app.world().resource::<AssetServer>().clone();
        let h: Handle<Image> = server.load("same.png");
        let handles = [h.clone(), h.clone(), h.clone()];
        for _ in 0..500 {
            app.update();
            if server.load_state(&h).is_failed() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(server.load_state(&h).is_failed());
        let mut r = Retries::default();
        let (again, _) = r.step(&server, handles.iter(), 0.0);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(again, 1, "eine Datei, eine Neuanforderung");
        assert_eq!(r.waiting.len(), 1);
        assert_eq!(r.attempts.values().copied().collect::<Vec<_>>(), [1], "ein Versuch je Runde");
    }

    /// Jede fehlende Datei wird genau `MAX_RETRIES`-mal neu angefordert, auch eine, die erst
    /// ausfällt, nachdem eine andere schon aufgegeben ist (Gegenprüfung F02)
    #[test]
    fn every_file_gets_its_own_retries() {
        let dir = std::env::temp_dir().join(format!("ferrum-retries-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
            bevy::image::ImagePlugin::default(),
        ))
        .register_asset_loader(bevy::image::ImageLoader::new(bevy::image::CompressedImageFormats::empty()))
        .init_resource::<Probe>()
        .add_systems(Update, probe);
        let server = app.world().resource::<AssetServer>().clone();
        let run_until = |app: &mut App, path: &str| {
            for _ in 0..1500 {
                app.update();
                if app.world().resource::<Probe>().0.given_up.iter().any(|p| p.path().to_str() == Some(path)) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            panic!("{path} nicht aufgegeben");
        };
        let a: Handle<Image> = server.load("a.png");
        app.world_mut().resource_mut::<Probe>().1.push(a);
        run_until(&mut app, "a.png");
        let b: Handle<Image> = server.load("b.png");
        app.world_mut().resource_mut::<Probe>().1.push(b);
        run_until(&mut app, "b.png");
        let _ = std::fs::remove_dir_all(&dir);
        let r = &app.world().resource::<Probe>().0;
        let mut tries: Vec<(String, u32)> = r.attempts.iter().map(|(p, n)| (p.to_string(), *n)).collect();
        tries.sort();
        assert_eq!(tries, [("a.png".to_string(), MAX_RETRIES), ("b.png".to_string(), MAX_RETRIES)]);
    }
}

#[cfg(test)]
mod reload_tests {
    use super::*;

    /// Ein Bild, das beim ersten Versuch fehlt, lässt sich neu anfordern und behält dabei seine
    /// Einstellung (linear statt sRGB, wichtig für Normalmaps)
    #[test]
    fn a_failed_texture_loads_on_reload_with_its_settings() {
        let dir = std::env::temp_dir().join(format!("ferrum-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("terrain")).unwrap();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin { file_path: dir.to_string_lossy().into_owned(), ..default() },
            bevy::image::ImagePlugin::default(),
        ))
        // ohne Grafikteil meldet sonst niemand den Bildlader an
        .register_asset_loader(bevy::image::ImageLoader::new(bevy::image::CompressedImageFormats::empty()));
        let server = app.world().resource::<AssetServer>().clone();
        let h: Handle<Image> = server.load_builder().with_settings(|s: &mut ImageLoaderSettings| s.is_srgb = false).load("terrain/rock_ao.jpg");
        let settle = |app: &mut App, want: fn(&bevy::asset::LoadState) -> bool| {
            for _ in 0..500 {
                app.update();
                if want(&server.load_state(&h)) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            false
        };
        let ok = settle(&mut app, |s| s.is_failed());
        assert!(ok, "ohne Datei schlägt das Laden fehl: {:?}", server.load_state(&h));
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/terrain/rock_ao.jpg"), dir.join("terrain/rock_ao.jpg")).unwrap();
        server.reload(h.path().unwrap().clone());
        assert!(settle(&mut app, |s| s.is_loaded()), "nach dem Neuladen ist das Bild da");
        let img = app.world().resource::<Assets<Image>>().get(&h).expect("Bild");
        assert!(!img.texture_descriptor.format.is_srgb(), "Einstellung linear bleibt erhalten");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
