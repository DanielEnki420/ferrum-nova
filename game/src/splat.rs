//! Gelände-Material: vier echte Bodentexturen (CC0, ambientCG) als Texture-Arrays.
//!
//! Die Mischgewichte (Erde, Geröll, Fels, Gras) stehen pro Vertex in der Vertexfarbe.
//! Der Shader mischt die Schichten höhenbasiert, legt Fels dreiplanar auf steile Flanken
//! und bricht die Kachelung mit einer zweiten, gedrehten Abtastung auf.

use crate::terrain;
use bevy::asset::{AssetLoadFailedEvent, AssetPath, RenderAssetUsages};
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
    /// Schon wiederholte Ladeversuche und wann der nächste fällig ist (Sekunden Echtzeit)
    retries: u32,
    next_try: f32,
    /// Neu angeforderte Bilder, deren Ergebnis noch aussteht: Bevy meldet sie bis dahin weiter als
    /// fehlgeschlagen, sie dürfen also nicht gleich noch einmal zählen
    waiting: Vec<AssetPath<'static>>,
}

/// So oft wird ein fehlgeschlagenes Bild neu angefordert, bevor das Ersatzgelände kommt:
/// Ein einzelner Aussetzer im Netz soll nicht die ganze Bodentextur kosten.
pub const MAX_RETRIES: u32 = 3;
/// Wartezeit vor dem n-ten neuen Versuch: n mal so lang (in Tests kurz)
pub const RETRY_GAP: f32 = if cfg!(test) { 0.05 } else { 1.5 };

#[derive(Debug, PartialEq)]
pub enum Retry {
    /// Kurz warten, damit der Server nicht im Takt der Bilder bestürmt wird
    Wait,
    /// Fehlgeschlagene Bilder jetzt neu anfordern
    Now,
    /// Aufgeben: Ersatzgelände
    GiveUp,
}

/// Pfade der fehlgeschlagenen Dateien, ohne die gerade neu angeforderten
pub fn still_failed<'a, A: Asset>(server: &AssetServer, handles: impl Iterator<Item = &'a Handle<A>>, waiting: &[AssetPath<'static>]) -> Vec<AssetPath<'static>> {
    handles.filter(|h| server.load_state(*h).is_failed()).filter_map(|h| h.path().cloned()).filter(|p| !waiting.contains(p)).collect()
}

pub fn retry_step(retries: u32, next_try: f32, now: f32) -> Retry {
    if now < next_try {
        Retry::Wait
    } else if retries < MAX_RETRIES {
        Retry::Now
    } else {
        Retry::GiveUp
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
        retries: 0,
        next_try: 0.0,
        waiting: Vec::new(),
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
        p.waiting.retain(|w| *w != f.path);
    }
    let failed = still_failed(&server, p.color.iter().chain(&p.normal).chain(&p.rough).chain(&p.ao), &p.waiting);
    if !failed.is_empty() {
        let now = time.elapsed_secs();
        match retry_step(p.retries, p.next_try, now) {
            Retry::Wait => return,
            Retry::Now => {
                p.retries += 1;
                p.next_try = now + RETRY_GAP * p.retries as f32;
                warn!("Geländetexturen: {} Bild(er) nicht geladen, Versuch {} von {MAX_RETRIES}", failed.len(), p.retries);
                // Bevy behält beim Neuladen die Einstellungen des Bildes (linear statt sRGB)
                for path in failed {
                    server.reload(path.clone());
                    p.waiting.push(path);
                }
                return;
            }
            Retry::GiveUp => {
                warn!("Geländetexturen fehlen, nutze prozedurales Gelände");
                commands.remove_resource::<PendingTerrain>();
                spawn_fallback(&mut commands, &mut meshes, &mut images, &mut std_mats);
                return;
            }
        }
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

    #[test]
    fn failed_textures_are_retried_before_giving_up() {
        assert_eq!(retry_step(0, 0.0, 0.0), Retry::Now, "erster Fehler: sofort neu anfordern");
        assert_eq!(retry_step(1, 1.5, 1.0), Retry::Wait, "danach erst nach einer Pause");
        assert_eq!(retry_step(1, 1.5, 1.6), Retry::Now);
        assert_eq!(retry_step(MAX_RETRIES - 1, 0.0, 9.0), Retry::Now);
        assert_eq!(retry_step(MAX_RETRIES, 0.0, 9.0), Retry::GiveUp, "nach allen Versuchen: Ersatzgelände");
        assert_eq!(retry_step(MAX_RETRIES, 20.0, 9.0), Retry::Wait, "auch der letzte Versuch bekommt seine Zeit");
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
