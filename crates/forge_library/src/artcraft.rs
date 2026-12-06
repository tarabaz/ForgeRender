//! Import dei materiali esportati da **MaterialCraft** e **TextureCraft** (suite ArtCraft,
//! <https://github.com/storytold/materialcraft>, <https://github.com/storytold/texturecraft>).
//!
//! Cosa scrivono i due programmi (verificato sui sorgenti, dicembre 2026):
//!
//! - **MaterialCraft** (materiali procedurali, tileable):
//!   - *File ▸ Export* con il profilo "maps": un'immagine per uscita del grafo, chiamata
//!     `$(graph)_$(identifier).png` (modello predefinito). Le uscite del modello PBR sono
//!     `basecolor`, `normal`, `roughness`, `metallic`, `height`, `ambientocclusion`, tutte in
//!     minuscolo. Il nodo Normal di MaterialCraft lavora di serie in convenzione **DirectX**.
//!   - Profilo "materialx": `material.mtlx` (OpenPBR) più le mappe con il nome dell'input e
//!     un hash (`base_color-<sha256>.png`, `specular_roughness-….png`, …). Qui la normal è
//!     sempre OpenGL (Y+) e la height è un EXR con segno, centrato sullo zero.
//!   - `.mcmat` (*Send to TextureCraft*): è il **grafo** procedurale, non immagini. Non si può
//!     importare senza il motore di MaterialCraft: va esportato prima come mappe.
//! - **TextureCraft** (pittura su mesh, texture legate agli UV del modello):
//!   - un file per mappa con il modello `$mesh_$textureSet_<suffisso>` del preset scelto
//!     (predefinito: i canali del documento, `baseColor`, `roughness`, `ambientOcclusion`…;
//!     poi glTF, Unreal, Unity, Godot, Blender, OpenPBR, USD, Sketchfab, Roblox, Redshift);
//!     una cartella può contenere **più set di texture**, cioè più materiali;
//!   - mappe impacchettate: `OcclusionRoughnessMetallic`/`orm` (R AO, G rugosità, B metallo),
//!     `MaskMap` di Unity HDRP (R metallo, G AO, A levigatezza), `MetallicSmoothness`/
//!     `MetallicMap` (R metallo, A levigatezza), `SpecularGlossiness` (A lucidità);
//!   - l'opacità sta spesso nell'alfa del colore di base;
//!   - con l'opzione MaterialX, un `<mesh>_<set>.mtlx` OpenPBR per ogni set.
//!
//! Le mappe che ForgeRender non usa (emissione, clear coat, sheen, anisotropia, SSS…) si
//! elencano nelle note del materiale invece di finire in uno slot sbagliato.

use crate::detect::{self, MapSet};
use crate::store::{self, LibraryMaterial};
use anyhow::{bail, Context};
use forge_scene::{Projection, TextureMapping};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Programma che ha prodotto il materiale (decide proiezione e convenzione della normal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Materiale procedurale tileable: proiezione Box.
    MaterialCraft,
    /// Texture dipinte sugli UV del modello: proiezione UV.
    TextureCraft,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::MaterialCraft => "MaterialCraft",
            Tool::TextureCraft => "TextureCraft",
        }
    }
}

/// Convenzione della normal map scelta da chi importa.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NormalConvention {
    /// Dedotta dal preset (vedi [`scan`]).
    #[default]
    Auto,
    OpenGl,
    DirectX,
}

/// Canale di una mappa impacchettata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Ao,
    Roughness,
    /// Levigatezza/lucidità: rugosità invertita.
    Gloss,
    Metallic,
}

/// Mappa con più grandezze nei canali R, G, B, A.
#[derive(Clone, Debug, PartialEq)]
pub struct Packed {
    pub file: PathBuf,
    pub channels: [Option<Role>; 4],
}

/// Un materiale trovato in una cartella di export.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub tool: Tool,
    /// Mappe singole (`packed` resta vuoto: le impacchettate sono in [`Found::packed`]).
    pub maps: MapSet,
    pub packed: Vec<Packed>,
    /// File MaterialX da cui vengono le mappe, se c'è.
    pub mtlx: Option<PathBuf>,
    /// Height con segno centrata sullo zero (EXR del profilo MaterialX).
    pub height_signed: bool,
    pub notes: Vec<String>,
}

/// Cosa indica il suffisso di un file esportato.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    BaseColor,
    /// Colore di base usato solo se manca `BaseColor` (canale `diffuse`).
    Diffuse,
    Roughness,
    Gloss,
    Metallic,
    Normal,
    Height,
    /// Height usata solo se manca `Height` (canale `displacement`).
    Displacement,
    Ao,
    Opacity,
    Packed([Option<Role>; 4]),
    /// Mappa riconosciuta che ForgeRender non usa (nome per le note).
    Unused(&'static str),
}

const ORM: [Option<Role>; 4] = [Some(Role::Ao), Some(Role::Roughness), Some(Role::Metallic), None];

/// Suffissi dei nomi (`<prefisso>_<suffisso>`), confrontati senza badare alle maiuscole.
/// Si prova prima il più lungo: `specular_roughness` vince su `roughness`.
const SUFFIXES: &[(&str, Slot)] = &[
    // Canali di TextureCraft (preset predefinito e "Separate maps") e uscite di MaterialCraft.
    ("basecolor", Slot::BaseColor),
    ("diffuse", Slot::Diffuse),
    ("metallic", Slot::Metallic),
    ("roughness", Slot::Roughness),
    ("glossiness", Slot::Gloss),
    ("normal", Slot::Normal),
    ("height", Slot::Height),
    ("displacement", Slot::Displacement),
    ("opacity", Slot::Opacity),
    ("ambientocclusion", Slot::Ao),
    ("emissive", Slot::Unused("emissione")),
    ("specularlevel", Slot::Unused("specular level")),
    ("specular", Slot::Unused("specular")),
    ("specularcolor", Slot::Unused("colore speculare")),
    ("specularweight", Slot::Unused("peso speculare")),
    ("specularedgecolor", Slot::Unused("colore speculare ai bordi")),
    ("coatweight", Slot::Unused("clear coat")),
    ("coatopacity", Slot::Unused("clear coat")),
    ("coatroughness", Slot::Unused("rugosità del clear coat")),
    ("coatcolor", Slot::Unused("colore del clear coat")),
    ("coatnormal", Slot::Unused("normal del clear coat")),
    ("coatanisotropy", Slot::Unused("anisotropia del clear coat")),
    ("coatspecularlevel", Slot::Unused("specular del clear coat")),
    ("coattangent", Slot::Unused("tangente del clear coat")),
    ("coatior", Slot::Unused("IOR del clear coat")),
    ("sheenweight", Slot::Unused("sheen")),
    ("sheenopacity", Slot::Unused("sheen")),
    ("sheencolor", Slot::Unused("colore sheen")),
    ("sheenroughness", Slot::Unused("rugosità sheen")),
    ("anisotropylevel", Slot::Unused("anisotropia")),
    ("anisotropyangle", Slot::Unused("angolo di anisotropia")),
    ("scatterweight", Slot::Unused("subsurface")),
    ("scattering", Slot::Unused("subsurface")),
    ("scatteringcolor", Slot::Unused("colore subsurface")),
    ("subsurfacecolor", Slot::Unused("colore subsurface")),
    ("subsurfaceradiusscale", Slot::Unused("raggio subsurface")),
    ("transmission", Slot::Unused("trasmissione")),
    ("transmissive", Slot::Unused("trasmissione")),
    ("transmissioncolor", Slot::Unused("colore di trasmissione")),
    ("translucency", Slot::Unused("traslucenza")),
    ("absorptioncolor", Slot::Unused("colore di assorbimento")),
    ("baseweight", Slot::Unused("peso del colore di base")),
    ("basediffuseroughness", Slot::Unused("rugosità diffusa")),
    ("thinfilmweight", Slot::Unused("film sottile")),
    ("tangent", Slot::Unused("tangente")),
    ("blendingmask", Slot::Unused("maschera di fusione")),
    ("ior", Slot::Unused("IOR")),
    ("reflection", Slot::Unused("riflessione")),
    ("ambient", Slot::Unused("ambient")),
    ("bump", Slot::Unused("bump")),
    // glTF, Unreal, Unity, Godot, Blender, Sketchfab, Roblox, Redshift.
    ("occlusionroughnessmetallic", Slot::Packed(ORM)),
    ("orm", Slot::Packed(ORM)),
    ("emission", Slot::Unused("emissione")),
    ("clearcoat", Slot::Unused("clear coat")),
    ("sheen", Slot::Unused("sheen")),
    ("subsurfacemask", Slot::Unused("maschera subsurface")),
    ("basemap", Slot::BaseColor),
    ("albedo", Slot::BaseColor),
    ("color", Slot::BaseColor),
    (
        "maskmap",
        Slot::Packed([Some(Role::Metallic), Some(Role::Ao), None, Some(Role::Gloss)]),
    ),
    (
        "metallicsmoothness",
        Slot::Packed([Some(Role::Metallic), None, None, Some(Role::Gloss)]),
    ),
    ("metallicmap", Slot::Packed([Some(Role::Metallic), None, None, Some(Role::Gloss)])),
    ("specularglossiness", Slot::Packed([None, None, None, Some(Role::Gloss)])),
    ("normalmap", Slot::Normal),
    ("occlusion", Slot::Ao),
    ("occlusionmap", Slot::Ao),
    ("emissionmap", Slot::Unused("emissione")),
    ("metalness", Slot::Metallic),
    ("reflectionroughness", Slot::Roughness),
    ("emissioncolor", Slot::Unused("emissione")),
    ("subsurfaceweight", Slot::Unused("subsurface")),
    // OpenPBR (preset "OpenPBR (separate maps)" e mappe del profilo MaterialX).
    ("base_color", Slot::BaseColor),
    ("base_metalness", Slot::Metallic),
    ("specular_roughness", Slot::Roughness),
    ("specular_roughness_anisotropy", Slot::Unused("anisotropia")),
    ("coat_weight", Slot::Unused("clear coat")),
    ("coat_roughness", Slot::Unused("rugosità del clear coat")),
    ("fuzz_weight", Slot::Unused("sheen")),
    ("fuzz_color", Slot::Unused("colore sheen")),
    ("fuzz_roughness", Slot::Unused("rugosità sheen")),
    ("transmission_weight", Slot::Unused("trasmissione")),
    ("subsurface_weight", Slot::Unused("subsurface")),
    ("emission_color", Slot::Unused("emissione")),
    ("geometry_opacity", Slot::Opacity),
    ("geometry_normal", Slot::Normal),
    // USD Preview Surface.
    ("diffusecolor", Slot::BaseColor),
    ("emissivecolor", Slot::Unused("emissione")),
    ("clearcoatroughness", Slot::Unused("rugosità del clear coat")),
];

/// Suffissi che si trovano solo nelle uscite PBR di MaterialCraft (TextureCraft usa
/// `baseColor` e `ambientOcclusion`).
const MATERIALCRAFT_IDENTIFIERS: [&str; 2] = ["basecolor", "ambientocclusion"];

/// Separa `<prefisso>_<suffisso>` riconoscendo il suffisso più lungo. Accetta anche il trattino
/// e l'hash del profilo MaterialX (`base_color-<64 cifre esadecimali>`).
fn split_suffix(stem: &str) -> Option<(&str, Slot, &str)> {
    let stem = strip_hash(stem);
    let lower = stem.to_ascii_lowercase();
    let mut best: Option<(usize, Slot)> = None;
    for (suffix, slot) in SUFFIXES {
        if lower == *suffix {
            if best.is_none_or(|(len, _)| suffix.len() > len) {
                best = Some((suffix.len(), *slot));
            }
            continue;
        }
        if lower.len() > suffix.len() + 1 && lower.ends_with(suffix) {
            let sep = lower.as_bytes()[lower.len() - suffix.len() - 1];
            if (sep == b'_' || sep == b'-' || sep == b' ') && best.is_none_or(|(len, _)| suffix.len() > len) {
                best = Some((suffix.len(), *slot));
            }
        }
    }
    let (len, slot) = best?;
    let prefix = if stem.len() == len { "" } else { &stem[..stem.len() - len - 1] };
    Some((prefix, slot, &stem[stem.len() - len..]))
}

/// Toglie `-<hash sha256>` dai nomi del profilo MaterialX di MaterialCraft.
fn strip_hash(stem: &str) -> &str {
    match stem.rsplit_once('-') {
        Some((head, hash)) if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) => head,
        _ => stem,
    }
}

/// Nome leggibile di un materiale dal prefisso dei file: `cube_default` → `cube default`.
fn display_name(prefix: &str, fallback: &str) -> String {
    let s = prefix.replace(['_', '-'], " ");
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() {
        fallback.to_string()
    } else {
        s
    }
}

fn is_hdr(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exr") || e.eq_ignore_ascii_case("hdr"))
}

/// Accumula le mappe di un materiale.
#[derive(Default)]
struct Builder {
    maps: MapSet,
    diffuse: Option<PathBuf>,
    displacement: Option<PathBuf>,
    gloss: Option<PathBuf>,
    packed: Vec<Packed>,
    unused: Vec<String>,
    suffixes: Vec<String>,
}

impl Builder {
    fn put(&mut self, slot: Slot, file: &Path, suffix: &str) {
        let set = |s: &mut Option<PathBuf>| {
            if s.is_none() {
                *s = Some(file.to_path_buf());
            }
        };
        self.suffixes.push(suffix.to_string());
        match slot {
            Slot::BaseColor => set(&mut self.maps.base_color),
            Slot::Diffuse => set(&mut self.diffuse),
            Slot::Roughness => set(&mut self.maps.roughness),
            Slot::Gloss => set(&mut self.gloss),
            Slot::Metallic => set(&mut self.maps.metallic),
            Slot::Normal => set(&mut self.maps.normal),
            Slot::Height => set(&mut self.maps.height),
            Slot::Displacement => set(&mut self.displacement),
            Slot::Ao => set(&mut self.maps.ao),
            Slot::Opacity => set(&mut self.maps.opacity),
            Slot::Packed(channels) => self.packed.push(Packed {
                file: file.to_path_buf(),
                channels,
            }),
            Slot::Unused(what) => {
                if !self.unused.iter().any(|u| u == what) {
                    self.unused.push(what.to_string());
                }
            }
        }
    }

    fn has(&self, suffix: &str) -> bool {
        self.suffixes.iter().any(|s| s.eq_ignore_ascii_case(suffix))
    }

    fn has_exact(&self, suffix: &str) -> bool {
        self.suffixes.iter().any(|s| s == suffix)
    }

    fn finish(mut self, name: String, tool: Tool, mtlx: Option<PathBuf>, normal: NormalConvention) -> Found {
        let mut notes = Vec::new();
        if self.maps.base_color.is_none() {
            self.maps.base_color = self.diffuse.take();
        }
        if self.maps.height.is_none() {
            self.maps.height = self.displacement.take();
        }
        if self.maps.roughness.is_none() {
            if let Some(g) = self.gloss.take() {
                self.maps.roughness = Some(g);
                self.maps.roughness_is_gloss = true;
            }
        }
        // Convenzione della normal: OpenGL salvo i preset che la scrivono DirectX.
        let directx = match normal {
            NormalConvention::OpenGl => false,
            NormalConvention::DirectX => true,
            NormalConvention::Auto if mtlx.is_some() => false,
            NormalConvention::Auto => {
                let materialcraft = MATERIALCRAFT_IDENTIFIERS.iter().any(|s| self.has_exact(s));
                let unreal_sss = self.has("occlusionroughnessmetallic") && self.has("subsurfacemask");
                let sketchfab = self.has_exact("Metalness") && self.has_exact("AmbientOcclusion");
                if self.maps.normal.is_some() && materialcraft {
                    notes.push(
                        "normal letta in convenzione DirectX (predefinita del nodo Normal di MaterialCraft): \
                         se il rilievo sembra rovesciato, togli DirectX nel pannello"
                            .to_string(),
                    );
                } else if self.maps.normal.is_some() && self.has("occlusionroughnessmetallic") && !unreal_sss {
                    notes.push(
                        "normal letta in convenzione OpenGL (preset glTF); se hai esportato col preset Unreal \
                         attiva DirectX nel pannello"
                            .to_string(),
                    );
                }
                materialcraft || unreal_sss || sketchfab
            }
        };
        self.maps.normal_directx = self.maps.normal.is_some() && directx;
        let height_signed = self.maps.height.as_deref().is_some_and(is_hdr) && mtlx.is_some();
        if !self.unused.is_empty() {
            notes.push(format!("mappe non usate da ForgeRender: {}", self.unused.join(", ")));
        }
        Found {
            name,
            tool,
            maps: self.maps,
            packed: self.packed,
            mtlx,
            height_signed,
            notes,
        }
    }

    fn is_empty(&self) -> bool {
        self.maps.is_empty() && self.diffuse.is_none() && self.displacement.is_none() && self.gloss.is_none() && self.packed.is_empty()
    }
}

/// Texture di un file MaterialX OpenPBR (o Standard Surface): `(input, file)` con il percorso
/// del file com'è scritto, già unito a `fileprefix`.
pub fn mtlx_textures(xml: &str) -> Vec<(String, String)> {
    use crate::mtlx::{elements, MtlxElement};
    let els = elements(xml);
    let prefix = els
        .iter()
        .find(|e| e.kind == "materialx")
        .and_then(|e| e.attr("fileprefix"))
        .unwrap_or("")
        .to_string();
    let by_name = |name: &str| els.iter().position(|e| e.attr("name") == Some(name) && e.kind != "input");
    let child_input = |parent: usize, name: &str| -> Option<&MtlxElement> {
        els.iter()
            .find(|e| e.parent == Some(parent) && e.kind == "input" && e.attr("name") == Some(name))
    };
    // File dell'immagine collegata a `node` (attraverso normalmap e nodi a un ingresso).
    let file_of = |mut node: usize| -> Option<String> {
        for _ in 0..8 {
            if let Some(f) = child_input(node, "file").and_then(|i| i.attr("value")) {
                return Some(format!("{prefix}{f}"));
            }
            let next = ["in", "input", "in1"]
                .iter()
                .find_map(|n| child_input(node, n).and_then(|i| i.attr("nodename")))?;
            node = by_name(next)?;
        }
        None
    };
    let mut out = Vec::new();
    for (i, e) in els.iter().enumerate() {
        let shader = matches!(e.kind.as_str(), "open_pbr_surface" | "standard_surface");
        let displacement = e.kind == "displacement";
        if !shader && !displacement {
            continue;
        }
        for input in els.iter().filter(|c| c.parent == Some(i) && c.kind == "input") {
            let (Some(name), Some(node)) = (input.attr("name"), input.attr("nodename")) else {
                continue;
            };
            let name = match (displacement, name) {
                (true, "displacement") => "height",
                (true, _) => continue,
                // Standard Surface → nomi OpenPBR.
                (false, "metalness") => "base_metalness",
                (false, "normal") => "geometry_normal",
                (false, "opacity") => "geometry_opacity",
                (false, "emission_color") => "emission_color",
                (false, n) => n,
            };
            if let Some(f) = by_name(node).and_then(file_of) {
                out.push((name.to_string(), f));
            }
        }
    }
    out
}

/// Nome del materiale scritto nel file MaterialX (`surfacematerial name=…`).
fn mtlx_material_name(xml: &str) -> Option<String> {
    crate::mtlx::elements(xml)
        .into_iter()
        .find(|e| e.kind == "surfacematerial")
        .and_then(|e| e.attr("name").map(str::to_string))
}

/// Cerca i materiali ArtCraft in una cartella (anche nelle sottocartelle di primo livello).
///
/// 1. Ogni `.mtlx` OpenPBR diventa un materiale con le mappe che nomina (le mappe UDIM si
///    saltano con una nota).
/// 2. Le altre immagini si raggruppano per prefisso (`<mesh>_<set>` o `<grafo>`) secondo i
///    suffissi dei preset di TextureCraft e delle uscite di MaterialCraft.
pub fn scan(dir: &Path, normal: NormalConvention) -> anyhow::Result<Vec<Found>> {
    if !dir.is_dir() {
        if dir.extension().is_some_and(|e| e.eq_ignore_ascii_case("mcmat")) {
            bail!(
                "{} è un grafo MaterialCraft (.mcmat), non un set di immagini: in MaterialCraft usa \
                 File ▸ Export (profilo \"maps\" o \"materialx\") e importa la cartella",
                dir.display()
            );
        }
        bail!("{} non è una cartella", dir.display());
    }
    let images = detect::image_files(dir);
    let mut used: Vec<PathBuf> = Vec::new();
    let mut found = Vec::new();

    let mut mtlx_files = crate::paths::list_files(dir, &["mtlx"], 1);
    mtlx_files.sort();
    for mtlx in &mtlx_files {
        let Ok(xml) = std::fs::read_to_string(mtlx) else { continue };
        let textures = mtlx_textures(&xml);
        if textures.is_empty() {
            continue;
        }
        let base = mtlx.parent().unwrap_or(dir);
        let mut b = Builder::default();
        let mut udim = false;
        for (input, file) in &textures {
            if file.contains("<UDIM>") || file.contains("<udim>") {
                udim = true;
                continue;
            }
            let path = base.join(file);
            if !path.is_file() {
                continue;
            }
            let slot = SUFFIXES
                .iter()
                .find(|(s, _)| *s == input.as_str())
                .map(|(_, slot)| *slot)
                .unwrap_or(Slot::Unused("altro input MaterialX"));
            b.put(slot, &path, input);
            used.push(path);
        }
        if b.is_empty() {
            continue;
        }
        let stem = mtlx.file_stem().and_then(|s| s.to_str()).unwrap_or("Materiale");
        // MaterialCraft scrive sempre `material.mtlx`; TextureCraft `<mesh>_<set>.mtlx`.
        let (tool, raw) = if stem.eq_ignore_ascii_case("material") {
            let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or("Materiale");
            (Tool::MaterialCraft, mtlx_material_name(&xml).unwrap_or_else(|| folder.to_string()))
        } else {
            (Tool::TextureCraft, stem.to_string())
        };
        let mut f = b.finish(display_name(&raw, "Materiale"), tool, Some(mtlx.clone()), normal);
        if udim {
            f.notes
                .push("mappe UDIM (più tessere UV) saltate: ForgeRender legge una texture per slot".into());
        }
        found.push(f);
    }

    // Immagini non nominate dai MaterialX, raggruppate per prefisso.
    let mut groups: BTreeMap<String, Builder> = BTreeMap::new();
    let mut sorted: Vec<&PathBuf> = images.iter().filter(|p| !used.contains(p)).collect();
    // A parità di mappa vince il PNG (come nel riconoscimento generico).
    sorted.sort_by_key(|p| (format_rank(p), p.to_path_buf()));
    for p in sorted {
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((prefix, slot, suffix)) = split_suffix(stem) else {
            continue;
        };
        groups.entry(prefix.to_string()).or_default().put(slot, p, suffix);
    }
    let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or("Materiale").to_string();
    for (prefix, b) in groups {
        if b.is_empty() {
            continue;
        }
        let tool = if MATERIALCRAFT_IDENTIFIERS.iter().any(|s| b.has_exact(s)) {
            Tool::MaterialCraft
        } else {
            Tool::TextureCraft
        };
        found.push(b.finish(display_name(&prefix, &store::clean_name(&folder)), tool, None, normal));
    }
    Ok(found)
}

fn format_rank(p: &Path) -> u8 {
    match p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => 0,
        Some("tif" | "tiff" | "tga") => 1,
        Some("jpg" | "jpeg") => 2,
        Some("bmp") => 3,
        _ => 4,
    }
}

/// Estrae i canali di una mappa impacchettata che servono (slot ancora vuoti) come PNG in
/// scala di grigi. La metallicità tutta nera non si salva (materiale non metallico).
fn unpack(p: &Packed, out_dir: &Path, stem: &str, maps: &mut MapSet) -> anyhow::Result<()> {
    let img = image::open(&p.file)
        .with_context(|| format!("lettura di {}", p.file.display()))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    for (c, role) in p.channels.iter().enumerate() {
        let Some(role) = role else { continue };
        let free = match role {
            Role::Ao => maps.ao.is_none(),
            Role::Roughness | Role::Gloss => maps.roughness.is_none(),
            Role::Metallic => maps.metallic.is_none(),
        };
        if !free || (*role == Role::Metallic && img.pixels().all(|px| px.0[c] < 3)) {
            continue;
        }
        let name = match role {
            Role::Ao => "AO",
            Role::Roughness => "Roughness",
            Role::Gloss => "Gloss",
            Role::Metallic => "Metalness",
        };
        let gray = image::GrayImage::from_fn(w, h, |x, y| image::Luma([img.get_pixel(x, y).0[c]]));
        let path = out_dir.join(format!("{stem}_{name}.png"));
        gray.save(&path)?;
        match role {
            Role::Ao => maps.ao = Some(path),
            Role::Roughness => {
                maps.roughness = Some(path);
                maps.roughness_is_gloss = false;
            }
            Role::Gloss => {
                maps.roughness = Some(path);
                maps.roughness_is_gloss = true;
            }
            Role::Metallic => maps.metallic = Some(path),
        }
    }
    Ok(())
}

/// Opacità nell'alfa del colore di base (preset con "base color + alpha"): si estrae se l'alfa
/// non è tutta piena.
fn alpha_as_opacity(base: &Path, out_dir: &Path, stem: &str) -> anyhow::Result<Option<PathBuf>> {
    let img = image::open(base)?;
    if !img.color().has_alpha() {
        return Ok(None);
    }
    let img = img.to_rgba8();
    if img.pixels().all(|px| px.0[3] == 255) {
        return Ok(None);
    }
    let (w, h) = img.dimensions();
    let gray = image::GrayImage::from_fn(w, h, |x, y| image::Luma([img.get_pixel(x, y).0[3]]));
    let path = out_dir.join(format!("{stem}_Opacity.png"));
    gray.save(&path)?;
    Ok(Some(path))
}

/// Salva un materiale trovato da [`scan`] nella libreria (i file vengono copiati).
pub fn import(found: &Found, size_m: Option<f32>, source: &str) -> anyhow::Result<LibraryMaterial> {
    import_into(found, &crate::paths::materials_dir(), size_m, source)
}

/// Come [`import`], in una cartella dei materiali indicata.
fn import_into(found: &Found, materials_dir: &Path, size_m: Option<f32>, source: &str) -> anyhow::Result<LibraryMaterial> {
    std::fs::create_dir_all(materials_dir)?;
    let dest = store::unique_dir(materials_dir, &found.name);
    std::fs::create_dir_all(&dest)?;
    let result = (|| -> anyhow::Result<LibraryMaterial> {
        let copy = |p: &Option<PathBuf>| -> anyhow::Result<Option<PathBuf>> {
            let Some(p) = p else { return Ok(None) };
            let to = dest.join(p.file_name().context("nome di file non valido")?);
            if !to.exists() {
                std::fs::copy(p, &to).with_context(|| format!("copia di {}", p.display()))?;
            }
            Ok(Some(to))
        };
        let s = &found.maps;
        let mut local = MapSet {
            base_color: copy(&s.base_color)?,
            roughness: copy(&s.roughness)?,
            roughness_is_gloss: s.roughness_is_gloss,
            normal: copy(&s.normal)?,
            normal_directx: s.normal_directx,
            metallic: copy(&s.metallic)?,
            height: copy(&s.height)?,
            ao: copy(&s.ao)?,
            opacity: copy(&s.opacity)?,
            packed: None,
        };
        let stem = store::folder_name(&found.name).replace(' ', "_");
        for p in &found.packed {
            unpack(p, &dest, &stem, &mut local)?;
        }
        if local.opacity.is_none() {
            if let Some(base) = &local.base_color {
                local.opacity = alpha_as_opacity(base, &dest, &stem).unwrap_or(None);
            }
        }
        if local.is_empty() {
            bail!("«{}»: nessuna mappa utilizzabile", found.name);
        }
        let id = format!("lib:{}", dest.file_name().and_then(|n| n.to_str()).unwrap_or("materiale"));
        let mut m = store::material_from_maps(&found.name, &id, &local, size_m);
        if found.tool == Tool::TextureCraft {
            // Texture dipinte sugli UV del modello: una ripetizione (senza UV si ricade su Box).
            m.mapping = TextureMapping {
                projection: Projection::Uv,
                scale: 1.0,
                ..m.mapping
            };
        }
        if found.height_signed {
            m.displacement_mid = 0.0;
        }
        store::save(&dest, &m, source)?;
        if let Some(mtlx) = &found.mtlx {
            if let Some(n) = mtlx.file_name() {
                let _ = std::fs::copy(mtlx, dest.join(n));
            }
        }
        if !found.notes.is_empty() {
            store::set_notes(&dest, &found.notes)?;
        }
        store::load(&dest)
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dest);
    }
    result
}

/// Esito di [`import_dir`].
#[derive(Debug, Default)]
pub struct Summary {
    pub imported: Vec<LibraryMaterial>,
    /// Materiali non importati: (nome, errore).
    pub failed: Vec<(String, String)>,
}

/// Importa tutti i materiali ArtCraft di una cartella.
pub fn import_dir(dir: &Path, size_m: Option<f32>, normal: NormalConvention) -> anyhow::Result<Summary> {
    let found = scan(dir, normal)?;
    if found.is_empty() {
        bail!(
            "nessun materiale MaterialCraft/TextureCraft in {} (servono le mappe esportate, es. \
             *_baseColor.png, *_BaseColor.png, *_basecolor.png, o un .mtlx)",
            dir.display()
        );
    }
    let mut summary = Summary::default();
    for f in &found {
        let source = format!("{} (ArtCraft)", f.tool.label());
        match import(f, size_m, &source) {
            Ok(m) => summary.imported.push(m),
            Err(e) => summary.failed.push((f.name.clone(), format!("{e:#}"))),
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge_artcraft_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn png(path: &Path, rgba: [u8; 4]) {
        image::RgbaImage::from_pixel(4, 4, image::Rgba(rgba)).save(path).unwrap();
    }

    fn touch(dir: &Path, names: &[&str]) {
        for n in names {
            png(&dir.join(n), [128, 128, 128, 255]);
        }
    }

    fn file(f: &Option<PathBuf>) -> Option<String> {
        f.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned())
    }

    #[test]
    fn suffixes() {
        let s = |n: &str| split_suffix(n).map(|(p, slot, _)| (p.to_string(), slot));
        assert_eq!(s("cube_default_baseColor"), Some(("cube_default".into(), Slot::BaseColor)));
        assert_eq!(s("Bricks_basecolor"), Some(("Bricks".into(), Slot::BaseColor)));
        assert_eq!(
            s("cube_default_coatRoughness"),
            Some(("cube_default".into(), Slot::Unused("rugosità del clear coat")))
        );
        assert_eq!(s("m_s_specular_roughness"), Some(("m_s".into(), Slot::Roughness)));
        assert_eq!(s("m_s_coat_roughness").map(|x| x.1), Some(Slot::Unused("rugosità del clear coat")));
        assert_eq!(s("m_s_OcclusionRoughnessMetallic").map(|x| x.1), Some(Slot::Packed(ORM)));
        assert!(matches!(s("m_s_MaskMap").map(|x| x.1), Some(Slot::Packed(_))));
        assert_eq!(s("m_s_geometry_normal").map(|x| x.1), Some(Slot::Normal));
        assert_eq!(s("m_s_blendingMask").map(|x| x.1), Some(Slot::Unused("maschera di fusione")));
        let hash = "a".repeat(64);
        assert_eq!(s(&format!("base_color-{hash}")), Some(("".into(), Slot::BaseColor)));
        assert_eq!(s("notes"), None);
        assert_eq!(s("roughnessless"), None);
    }

    /// Preset predefinito di TextureCraft, due set di texture nella stessa cartella.
    #[test]
    fn texturecraft_default_preset_two_sets() {
        let d = tmp("tc_default");
        touch(
            &d,
            &[
                "chair_Wood_baseColor.png",
                "chair_Wood_roughness.png",
                "chair_Wood_coatRoughness.png",
                "chair_Wood_metallic.png",
                "chair_Wood_normal.png",
                "chair_Wood_height.png",
                "chair_Wood_ambientOcclusion.png",
                "chair_Wood_emissive.png",
                "chair_Fabric_baseColor.png",
                "chair_Fabric_roughness.png",
                "chair_Fabric_sheenColor.png",
            ],
        );
        let found = scan(&d, NormalConvention::Auto).unwrap();
        assert_eq!(found.len(), 2);
        let wood = found.iter().find(|f| f.name == "chair Wood").unwrap();
        assert_eq!(wood.tool, Tool::TextureCraft);
        assert_eq!(file(&wood.maps.roughness).as_deref(), Some("chair_Wood_roughness.png"));
        assert_eq!(file(&wood.maps.ao).as_deref(), Some("chair_Wood_ambientOcclusion.png"));
        assert!(!wood.maps.normal_directx);
        assert!(wood.notes.iter().any(|n| n.contains("emissione") && n.contains("clear coat")));
        let fabric = found.iter().find(|f| f.name == "chair Fabric").unwrap();
        assert_eq!(fabric.maps.count(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Uscite PBR di MaterialCraft (`$(graph)_$(identifier)`): normal DirectX.
    #[test]
    fn materialcraft_maps() {
        let d = tmp("mc_maps");
        touch(
            &d,
            &[
                "Brick_wall_basecolor.png",
                "Brick_wall_normal.png",
                "Brick_wall_roughness.png",
                "Brick_wall_metallic.png",
                "Brick_wall_height.png",
                "Brick_wall_ambientocclusion.png",
            ],
        );
        let found = scan(&d, NormalConvention::Auto).unwrap();
        assert_eq!(found.len(), 1);
        let f = &found[0];
        assert_eq!(f.name, "Brick wall");
        assert_eq!(f.tool, Tool::MaterialCraft);
        assert_eq!(f.maps.count(), 6);
        assert!(f.maps.normal_directx);
        assert!(f.notes.iter().any(|n| n.contains("DirectX")));
        // Scelta esplicita.
        assert!(!scan(&d, NormalConvention::OpenGl).unwrap()[0].maps.normal_directx);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Preset Unity HDRP e Unreal: mappe impacchettate.
    #[test]
    fn packed_presets() {
        let d = tmp("tc_packed");
        touch(&d, &["m_A_BaseMap.png", "m_A_MaskMap.png", "m_A_Normal.png"]);
        touch(
            &d,
            &[
                "m_B_BaseColor.png",
                "m_B_OcclusionRoughnessMetallic.png",
                "m_B_Normal.png",
                "m_B_SubsurfaceMask.png",
            ],
        );
        let found = scan(&d, NormalConvention::Auto).unwrap();
        let a = found.iter().find(|f| f.name == "m A").unwrap();
        assert_eq!(a.packed.len(), 1);
        assert_eq!(a.packed[0].channels[3], Some(Role::Gloss));
        assert!(a.maps.roughness.is_none());
        let b = found.iter().find(|f| f.name == "m B").unwrap();
        assert_eq!(b.packed[0].channels, ORM);
        assert!(b.maps.normal_directx, "Unreal Subsurface Profile: normal DirectX");
        let _ = std::fs::remove_dir_all(&d);
    }

    const MC_MTLX: &str = r#"<?xml version="1.0"?>
<materialx version="1.39" colorspace="lin_rec709">
  <open_pbr_surface name="OPBR_Rusty_metal" type="surfaceshader">
    <input name="base_color" type="color3" nodename="image_base_color" />
    <input name="specular_roughness" type="float" nodename="image_specular_roughness" />
    <input name="geometry_normal" type="vector3" nodename="normalmap" />
    <input name="emission_color" type="color3" nodename="image_emission_color" />
    <input name="emission_luminance" type="float" value="1" />
  </open_pbr_surface>
  <tiledimage name="image_base_color" type="color3">
    <input name="file" type="filename" value="base_color-HASH.png" colorspace="srgb_texture" />
  </tiledimage>
  <tiledimage name="image_specular_roughness" type="float">
    <input name="file" type="filename" value="specular_roughness-HASH.png" />
  </tiledimage>
  <tiledimage name="image_emission_color" type="color3">
    <input name="file" type="filename" value="emission_color-HASH.png" colorspace="srgb_texture" />
  </tiledimage>
  <tiledimage name="image_geometry_normal" type="vector3">
    <input name="file" type="filename" value="geometry_normal-HASH.png" />
  </tiledimage>
  <tiledimage name="image_height" type="float">
    <input name="file" type="filename" value="height-HASH.exr" />
  </tiledimage>
  <normalmap name="normalmap" type="vector3">
    <input name="in" type="vector3" nodename="image_geometry_normal" />
  </normalmap>
  <displacement name="DISP_Rusty_metal" type="displacementshader">
    <input name="displacement" type="float" nodename="image_height" />
    <input name="scale" type="float" value="1" />
  </displacement>
  <surfacematerial name="Rusty_metal" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="OPBR_Rusty_metal" />
    <input name="displacementshader" type="displacementshader" nodename="DISP_Rusty_metal" />
  </surfacematerial>
</materialx>"#;

    /// Profilo MaterialX di MaterialCraft (struttura di `craft_materialx::write_open_pbr`).
    #[test]
    fn materialcraft_materialx_profile() {
        let hash = "0123456789abcdef".repeat(4);
        let d = tmp("mc_mtlx");
        std::fs::write(d.join("material.mtlx"), MC_MTLX.replace("HASH", &hash)).unwrap();
        for n in ["base_color", "specular_roughness", "emission_color", "geometry_normal"] {
            png(&d.join(format!("{n}-{hash}.png")), [100, 100, 100, 255]);
        }
        std::fs::write(d.join(format!("height-{hash}.exr")), b"exr").unwrap();
        let t = mtlx_textures(&std::fs::read_to_string(d.join("material.mtlx")).unwrap());
        assert!(t.contains(&("geometry_normal".into(), format!("geometry_normal-{hash}.png"))));
        assert!(t.contains(&("height".into(), format!("height-{hash}.exr"))));
        let found = scan(&d, NormalConvention::Auto).unwrap();
        assert_eq!(
            found.len(),
            1,
            "le mappe del MaterialX non diventano un secondo materiale: {found:?}"
        );
        let f = &found[0];
        assert_eq!(f.name, "Rusty metal");
        assert_eq!(f.tool, Tool::MaterialCraft);
        assert!(f.maps.base_color.is_some() && f.maps.roughness.is_some() && f.maps.normal.is_some());
        assert!(!f.maps.normal_directx);
        assert!(f.height_signed);
        assert!(f.notes.iter().any(|n| n.contains("emissione")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn mcmat_is_explained() {
        let e = scan(Path::new("/non/esiste/Mattoni.mcmat"), NormalConvention::Auto).unwrap_err();
        assert!(format!("{e}").contains("File ▸ Export"));
    }

    /// Import completo nella libreria: ORM spacchettata, alfa del colore come opacità, UV.
    #[test]
    fn import_unpacks_into_library() {
        let lib = tmp("lib");
        let d = tmp("tc_import");
        png(&d.join("Cup_Ceramic_BaseColor.png"), [200, 10, 10, 128]);
        png(&d.join("Cup_Ceramic_OcclusionRoughnessMetallic.png"), [250, 90, 0, 255]);
        png(&d.join("Cup_Ceramic_Normal.png"), [128, 128, 255, 255]);
        let found = scan(&d, NormalConvention::Auto).unwrap();
        assert_eq!(found.len(), 1);
        let m = &import_into(&found[0], &lib, None, "TextureCraft (ArtCraft)").unwrap();
        assert_eq!(m.material.name, "Cup Ceramic");
        assert!(m.material.ao_texture.is_some());
        assert!(m.material.roughness_texture.is_some());
        assert!(m.material.metallic_texture.is_none(), "metallicità tutta nera non salvata");
        assert!(m.material.opacity_texture.is_some(), "alfa del colore di base");
        assert_eq!(m.material.mapping.projection, Projection::Uv);
        assert!(m.source.contains("TextureCraft"));
        assert!(m.notes.iter().any(|n| n.contains("glTF")));
        let rough = image::open(m.material.roughness_texture.as_ref().unwrap()).unwrap().to_luma8();
        assert_eq!(rough.get_pixel(0, 0).0[0], 90);
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&lib);
    }
}
