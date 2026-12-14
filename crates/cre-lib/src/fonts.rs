//! Font faces: what a font file says about itself, and picking one by name.
//!
//! KOReader registers its fonts at startup and then asks for a face by
//! family/bold/italic; the parsing and the selection are engine work, so they
//! live here rather than in the Lua module. The registry itself stays in
//! `cre-lua` (it is module state), and this module never keeps global state.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use read_fonts::TableProvider;

/// One font face (a file can hold several, e.g. a collection).
#[derive(Clone)]
pub struct FontFace {
    pub family: String,
    pub full_name: String,
    pub postscript_name: String,
    pub path: PathBuf,
    pub index: i32,
    pub weight: i32,
    pub italic: bool,
    pub monospace: bool,
    pub math: bool,
    pub color: bool,
    pub bitmap: bool,
}

/// Reads the faces of one font file.
///
/// Fonts can be tens of megabytes (CJK fallbacks) and this runs for every
/// registered face during startup, so the file is mmapped through
/// [`crate::load_font_blob`] instead of being copied.
pub fn parse_font_metadata(path: &Path) -> Vec<FontFace> {
    let Some(blob) = crate::load_font_blob(path) else {
        return Vec::new();
    };
    let data: &[u8] = (*blob).as_ref();
    read_fonts::FontRef::fonts(data)
        .enumerate()
        .filter_map(|(index, font)| {
            font.ok()
                .and_then(|font| parse_font_face(path, &font, index))
        })
        .collect()
}

/// Family name, weight and style of one face.
fn parse_font_face(path: &Path, font: &read_fonts::FontRef<'_>, index: usize) -> Option<FontFace> {
    let subfamily = font_name(font, read_fonts::types::NameId::TYPOGRAPHIC_SUBFAMILY_NAME)
        .or_else(|| font_name(font, read_fonts::types::NameId::SUBFAMILY_NAME))
        .unwrap_or_default();
    let full_name = font_name(font, read_fonts::types::NameId::FULL_NAME).unwrap_or_default();
    let postscript_name =
        font_name(font, read_fonts::types::NameId::POSTSCRIPT_NAME).unwrap_or_default();
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let family = font_name(font, read_fonts::types::NameId::WWS_FAMILY_NAME)
        .or_else(|| font_name(font, read_fonts::types::NameId::TYPOGRAPHIC_FAMILY_NAME))
        .or_else(|| font_name(font, read_fonts::types::NameId::FAMILY_NAME))
        .filter(|value| !value.is_empty())
        .or_else(|| infer_family(&full_name, &postscript_name))
        .filter(|value| !value.is_empty())
        .unwrap_or(stem);
    if family.is_empty() {
        return None;
    }

    let mut weight = infer_weight(&format!("{family} {subfamily} {postscript_name}"));
    let mut italic = contains_style_word(&subfamily, "italic")
        || contains_style_word(&subfamily, "oblique")
        || contains_style_word(&postscript_name, "italic")
        || contains_style_word(&postscript_name, "oblique");
    if let Ok(os2) = font.os2() {
        weight = i32::from(os2.us_weight_class());
        italic |= os2
            .fs_selection()
            .intersects(read_fonts::tables::os2::SelectionFlags::ITALIC);
    }
    let mut monospace = false;
    if let Ok(post) = font.post() {
        italic |= post.italic_angle().to_f64() != 0.0;
        monospace |= post.is_fixed_pitch() != 0;
    }
    if let Ok(os2) = font.os2() {
        monospace |= os2.panose_10().first().is_some_and(|family| *family == 5);
    }
    let math = font
        .data_for_tag(read_fonts::types::Tag::new(b"MATH"))
        .is_some();
    let color = font
        .data_for_tag(read_fonts::types::Tag::new(b"COLR"))
        .is_some();
    let bitmap = font
        .data_for_tag(read_fonts::types::Tag::new(b"CBDT"))
        .is_some()
        || font
            .data_for_tag(read_fonts::types::Tag::new(b"sbix"))
            .is_some();

    Some(FontFace {
        family,
        full_name,
        postscript_name,
        path: path.to_path_buf(),
        index: index as i32,
        weight,
        italic,
        monospace,
        math,
        color,
        bitmap,
    })
}

/// One name-table string, preferring a Windows/Unicode record in en-US.
fn font_name(font: &read_fonts::FontRef<'_>, name_id: read_fonts::types::NameId) -> Option<String> {
    let name_table = font.name().ok()?;
    let string_data = name_table.string_data();
    let mut best: Option<(u32, String)> = None;
    for record in name_table.name_record() {
        if record.name_id() != name_id || !record.is_unicode() {
            continue;
        }
        let score = match record.platform_id() {
            3 => 2,
            0 | 1 => 1,
            _ => 0,
        } + if record.language_id() == 0x0409 || record.language_id() == 0 {
            4
        } else {
            0
        };
        if score == 0 {
            continue;
        }
        let Ok(value) = record.string(string_data) else {
            continue;
        };
        let decoded = value.to_string();
        if decoded.is_empty() {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, decoded));
        }
    }
    best.map(|(_, value)| value)
}

/// A family name derived from the full/PostScript name when the name table has
/// no family record.
fn infer_family(full_name: &str, postscript_name: &str) -> Option<String> {
    let source = if !full_name.is_empty() {
        full_name
    } else if !postscript_name.is_empty() {
        postscript_name
    } else {
        return None;
    };
    let mut value = source.to_string();
    for style in [
        " Bold Italic",
        " Italic",
        " Bold",
        " Oblique",
        "-Bold Italic",
        "-Italic",
        "-Bold",
        "-Oblique",
        " BoldItalic",
        "-BoldItalic",
    ] {
        if let Some((family, _)) = value.rsplit_once(style) {
            value = family.to_string();
            break;
        }
    }
    (!value.is_empty()).then_some(value)
}

fn infer_weight(text: &str) -> i32 {
    let text = text.to_lowercase();
    for (word, weight) in [
        ("extrablack", 950),
        ("ultrablack", 950),
        ("black", 900),
        ("extrabold", 800),
        ("ultrabold", 800),
        ("demibold", 600),
        ("semibold", 600),
        ("bold", 700),
        ("extralight", 200),
        ("ultralight", 200),
        ("semilight", 350),
        ("demilight", 350),
        ("light", 300),
        ("medium", 500),
        ("thin", 100),
    ] {
        if text.contains(word) {
            return weight;
        }
    }
    if text.contains("regular") || text.contains("roman") || text.contains("book") {
        return 400;
    }
    400
}

/// True when `word` appears in `text` as a whole word ("Bold" in "SemiBold" is
/// not a match, "Bold Italic" is).
fn contains_style_word(text: &str, word: &str) -> bool {
    let text = text.to_lowercase();
    let mut start = 0;
    while let Some(offset) = text[start..].find(word) {
        let end = start + offset + word.len();
        let before_ok =
            start == 0 || !text[start - 1..].starts_with(|ch: char| ch.is_alphanumeric());
        let after_ok =
            end >= text.len() || !text[end..].starts_with(|ch: char| ch.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

/// Comparison key for a face or family name: no spaces, dashes or case.
pub fn normalize_face_name(name: &str) -> String {
    name.chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn font_matches(face: &FontFace, normalized: &str) -> bool {
    [
        face.family.as_str(),
        face.full_name.as_str(),
        face.postscript_name.as_str(),
    ]
    .iter()
    .any(|value| normalize_face_name(value) == normalized)
}

/// Stable order for a face list: family, weight, style, file.
pub fn sort_font_faces(faces: &mut [FontFace]) {
    faces.sort_by(|left, right| {
        left.family
            .to_lowercase()
            .cmp(&right.family.to_lowercase())
            .then_with(|| left.weight.cmp(&right.weight))
            .then_with(|| left.italic.cmp(&right.italic))
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.index.cmp(&right.index))
    });
}

/// The face a reader asks for by name.
///
/// A name can be a family, a full name or a PostScript name; an exact family
/// match wins, and among those the style closest to normal/bold and upright/
/// italic is chosen (instead of the first one in the list).
pub fn select_font_face(
    faces: &[FontFace],
    name: &str,
    bold: bool,
    italic: bool,
) -> Option<FontFace> {
    let normalized = normalize_face_name(name);
    let matches: Vec<&FontFace> = faces
        .iter()
        .filter(|face| font_matches(face, &normalized))
        .collect();
    let exact_family = matches
        .iter()
        .filter(|face| normalize_face_name(&face.family) == normalized)
        .copied()
        .collect::<Vec<_>>();
    let candidates: &[&FontFace] = if exact_family.is_empty() {
        &matches
    } else {
        &exact_family
    };
    candidates
        .iter()
        .copied()
        .min_by_key(|face| {
            let italic_penalty = usize::from(face.italic != italic);
            let weight_penalty = if bold {
                (face.weight - 700).abs()
            } else {
                (face.weight - 400).abs()
            };
            (
                face.family.to_lowercase(),
                italic_penalty,
                weight_penalty,
                face.path.clone(),
                face.index,
            )
        })
        .cloned()
}

/// Family names of a face list, one per family, in name order.
pub fn family_names(faces: &[FontFace]) -> Vec<String> {
    let mut families = BTreeMap::new();
    for face in faces {
        if face.family.is_empty() {
            continue;
        }
        families
            .entry(normalize_face_name(&face.family))
            .or_insert_with(|| face.family.clone());
    }
    families.into_values().collect()
}

/// Weights a family ships with, for the reader's weight slider.
pub fn available_weights(faces: &[FontFace], name: &str) -> Vec<i32> {
    let Some(anchor) = select_font_face(faces, name, false, false) else {
        return Vec::new();
    };
    let family = normalize_face_name(&anchor.family);
    let mut weights = faces
        .iter()
        .filter(|face| normalize_face_name(&face.family) == family)
        .map(|face| face.weight)
        .collect::<Vec<_>>();
    weights.sort_unstable();
    weights.dedup();
    weights
}

/// Files that hold a face of `name`'s family, one path per file.
///
/// A family spreads its regular, bold and italic faces over separate files
/// (a TTC/OTC is one file and already registers every face). Loading them all
/// is what lets `font-weight: bold` select a real bold face instead of falling
/// back to the regular one.
pub fn family_face_paths(faces: &[FontFace], name: &str) -> Vec<PathBuf> {
    let Some(anchor) = select_font_face(faces, name, false, false) else {
        return Vec::new();
    };
    let family = normalize_face_name(&anchor.family);
    let mut paths: Vec<PathBuf> = Vec::new();
    for face in faces {
        if normalize_face_name(&face.family) == family && !paths.contains(&face.path) {
            paths.push(face.path.clone());
        }
    }
    paths
}

/// Files that hold the regular/bold upright/italic faces of `name`'s family.
///
/// Fallback families do not need every one of their weights; the reader only
/// asks them for normal and bold text, upright and italic. Picking those four
/// faces keeps a long fallback list (CJK fonts are tens of megabytes each)
/// from mapping every weight of every family.
pub fn family_style_paths(faces: &[FontFace], name: &str) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
        if let Some(face) = select_font_face(faces, name, bold, italic)
            && !paths.contains(&face.path)
        {
            paths.push(face.path.clone());
        }
    }
    paths
}

/// One weight a family lacks exactly, so a face was relabelled to fill it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeightUpdate {
    pub family: String,
    pub old: i32,
    pub new: i32,
}

/// The fonts the reader has registered, and the reader's family preferences.
///
/// The registry owns no global state: `cre-lua` keeps it in a `OnceLock` and
/// this type stays testable.
#[derive(Default)]
pub struct FontRegistry {
    faces: Vec<FontFace>,
    /// Per-family preference, set by the reader's font menu; higher sorts
    /// earlier in [`Self::families`].
    bias: std::collections::HashMap<String, i32>,
}

impl FontRegistry {
    /// Parses a font file and adds the faces it has not seen yet.
    ///
    /// Returns how many faces were added.
    pub fn register_file(&mut self, path: &Path) -> usize {
        let faces = parse_font_metadata(path);
        let mut added = 0;
        for face in faces {
            if !self
                .faces
                .iter()
                .any(|font| font.path == face.path && font.index == face.index)
            {
                self.faces.push(face);
                added += 1;
            }
        }
        if added > 0 {
            sort_font_faces(&mut self.faces);
        }
        added
    }

    pub fn faces(&self) -> &[FontFace] {
        &self.faces
    }

    /// Family names, the reader's preferred ones first.
    pub fn families(&self) -> Vec<String> {
        let mut families = family_names(&self.faces)
            .into_iter()
            .map(|family| {
                let bias = self
                    .bias
                    .get(&normalize_face_name(&family))
                    .copied()
                    .unwrap_or(0);
                (bias, family)
            })
            .collect::<Vec<_>>();
        families.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        families.into_iter().map(|(_, family)| family).collect()
    }

    /// The face a reader asks for by name; see [`select_font_face`].
    pub fn resolve(&self, name: &str, bold: bool, italic: bool) -> Option<FontFace> {
        select_font_face(&self.faces, name, bold, italic)
    }

    pub fn weights(&self, name: &str) -> Vec<i32> {
        available_weights(&self.faces, name)
    }

    /// Every face file of `name`'s family; see [`family_face_paths`].
    pub fn family_face_paths(&self, name: &str) -> Vec<PathBuf> {
        family_face_paths(&self.faces, name)
    }

    /// The four regular/bold upright/italic face files; see
    /// [`family_style_paths`].
    pub fn family_style_paths(&self, name: &str) -> Vec<PathBuf> {
        family_style_paths(&self.faces, name)
    }

    /// Records the reader's preference for one family.
    pub fn set_bias(&mut self, name: &str, bias: i32, clear_others: bool) {
        let key = normalize_face_name(name);
        if clear_others {
            self.bias.clear();
        }
        if bias == 0 {
            self.bias.remove(&key);
        } else {
            self.bias.insert(key, bias);
        }
    }

    /// Relabels the closest face of a family that ships no exact regular (400)
    /// or bold (700) weight, so the reader's bold toggle finds something.
    ///
    /// A family with no weight below 700 cannot be regular, and one with none
    /// at or above 700 cannot be bold; those are left alone.
    pub fn regularize_weights(&mut self) -> Vec<WeightUpdate> {
        use std::collections::HashMap;
        let snapshot = self.faces.clone();
        let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, face) in snapshot.iter().enumerate() {
            let key = normalize_face_name(&face.family);
            if key.is_empty() {
                continue;
            }
            groups.entry(key).or_default().push(index);
        }
        let mut updates: Vec<(usize, WeightUpdate)> = Vec::new();
        for indexes in groups.values() {
            for italic in [false, true] {
                let mut regular: Option<usize> = None;
                let mut best_cost = i32::MAX;
                let mut bold: Option<usize> = None;
                let mut best_weight = i32::MAX;
                for index in indexes {
                    let face = &snapshot[*index];
                    if face.italic != italic {
                        continue;
                    }
                    if face.weight < 700 {
                        let cost = (face.weight - 401).abs();
                        if cost < best_cost {
                            regular = Some(*index);
                            best_cost = cost;
                        }
                    } else if face.weight < best_weight {
                        bold = Some(*index);
                        best_weight = face.weight;
                    }
                }
                if let Some(index) = regular {
                    let face = &snapshot[index];
                    if face.weight != 400 {
                        updates.push((
                            index,
                            WeightUpdate {
                                family: face.family.clone(),
                                old: face.weight,
                                new: 400,
                            },
                        ));
                    }
                }
                if let Some(index) = bold {
                    let face = &snapshot[index];
                    if face.weight != 700 {
                        updates.push((
                            index,
                            WeightUpdate {
                                family: face.family.clone(),
                                old: face.weight,
                                new: 700,
                            },
                        ));
                    }
                }
            }
        }
        if updates.is_empty() {
            return Vec::new();
        }
        let report = updates.iter().map(|(_, update)| update.clone()).collect();
        for (index, update) in updates {
            self.faces[index].weight = update.new;
        }
        sort_font_faces(&mut self.faces);
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A single-font sfnt with only a `name` table.
    ///
    /// `parse_font_face` reads the name table and treats a missing `OS/2` or
    /// `post` table as "no extra detail", so a font this small is enough to
    /// pin how names map to `FontFace`.
    fn tiny_font(names: &[(u16, &str)]) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut records = Vec::new();
        for (name_id, value) in names {
            let offset = strings.len() as u16;
            for unit in value.encode_utf16() {
                strings.extend_from_slice(&unit.to_be_bytes());
            }
            let length = strings.len() as u16 - offset;
            records.extend_from_slice(&3u16.to_be_bytes()); // platform: Windows
            records.extend_from_slice(&1u16.to_be_bytes()); // encoding: Unicode BMP
            records.extend_from_slice(&0x0409u16.to_be_bytes()); // language: en-US
            records.extend_from_slice(&name_id.to_be_bytes());
            records.extend_from_slice(&length.to_be_bytes());
            records.extend_from_slice(&offset.to_be_bytes());
        }
        let mut name = Vec::new();
        name.extend_from_slice(&0u16.to_be_bytes()); // version
        name.extend_from_slice(&(names.len() as u16).to_be_bytes());
        name.extend_from_slice(&(6 + records.len() as u16).to_be_bytes()); // string offset
        name.extend_from_slice(&records);
        name.extend_from_slice(&strings);
        while name.len() % 4 != 0 {
            name.push(0);
        }

        let mut font = Vec::new();
        font.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // sfnt version
        font.extend_from_slice(&1u16.to_be_bytes()); // one table
        font.extend_from_slice(&16u16.to_be_bytes()); // searchRange
        font.extend_from_slice(&0u16.to_be_bytes()); // entrySelector
        font.extend_from_slice(&0u16.to_be_bytes()); // rangeShift
        font.extend_from_slice(b"name");
        font.extend_from_slice(&0u32.to_be_bytes()); // checksum (not validated)
        font.extend_from_slice(&28u32.to_be_bytes()); // offset: header + directory
        font.extend_from_slice(&(name.len() as u32).to_be_bytes());
        font.extend_from_slice(&name);
        font
    }

    /// The font list KOReader shows comes from the `name` table. read-fonts is
    /// pinned to the version parley uses, so this test is what catches a bump
    /// that changes how a name record is decoded.
    #[test]
    fn font_names_come_from_the_name_table() {
        let data = tiny_font(&[
            (1, "Cre Test Family"),
            (2, "Bold Italic"),
            (4, "Cre Test Family Bold Italic"),
            (6, "CreTestFamily-BoldItalic"),
        ]);
        let font = read_fonts::FontRef::fonts(&data)
            .next()
            .expect("one font in the file")
            .expect("valid font");
        let face = parse_font_face(Path::new("/tmp/CreTest.ttf"), &font, 0).expect("face");
        assert_eq!(face.family, "Cre Test Family");
        assert_eq!(face.full_name, "Cre Test Family Bold Italic");
        assert_eq!(face.postscript_name, "CreTestFamily-BoldItalic");
        assert_eq!(face.weight, 700, "Bold in the name means weight 700");
        assert!(face.italic, "Italic in the subfamily must be recorded");
        assert!(!face.monospace);
        assert!(!face.math);
    }

    /// A font with no name records at all still needs a stable family, or the
    /// fonts menu shows an empty entry.
    #[test]
    fn a_font_without_names_falls_back_to_the_file_stem() {
        let data = tiny_font(&[]);
        let font = read_fonts::FontRef::fonts(&data)
            .next()
            .expect("one font in the file")
            .expect("valid font");
        let face = parse_font_face(Path::new("/tmp/SomeFont.ttf"), &font, 0).expect("face");
        assert_eq!(face.family, "SomeFont");
        assert_eq!(face.weight, 400);
        assert!(!face.italic);
    }

    fn face(family: &str, weight: i32, italic: bool) -> FontFace {
        FontFace {
            family: family.to_string(),
            full_name: format!("{family} {}", if italic { "Italic" } else { "Regular" }),
            postscript_name: format!("{}-{}", family.replace(' ', ""), weight),
            path: PathBuf::from(format!("/fonts/{family}-{weight}.ttf")),
            index: 0,
            weight,
            italic,
            monospace: false,
            math: false,
            color: false,
            bitmap: false,
        }
    }

    #[test]
    fn a_family_selects_the_closest_style() {
        let faces = vec![
            face("Cre Serif", 400, false),
            face("Cre Serif", 700, false),
            face("Cre Serif", 400, true),
            face("Other", 400, false),
        ];
        let normal = select_font_face(&faces, "cre serif", false, false).expect("normal");
        assert_eq!((normal.weight, normal.italic), (400, false));
        let bold = select_font_face(&faces, "CreSerif", true, false).expect("bold");
        assert_eq!((bold.weight, bold.italic), (700, false));
        let italic = select_font_face(&faces, "Cre Serif", false, true).expect("italic");
        assert_eq!((italic.weight, italic.italic), (400, true));
        assert!(select_font_face(&faces, "Missing", false, false).is_none());
    }

    #[test]
    fn family_paths_include_every_face_and_the_reader_styles() {
        let mut regular_italic = face("Cre Serif", 400, true);
        regular_italic.path = PathBuf::from("/fonts/Cre Serif-400i.ttf");
        let mut bold_italic = face("Cre Serif", 700, true);
        bold_italic.path = PathBuf::from("/fonts/Cre Serif-700i.ttf");
        let faces = vec![
            face("Cre Serif", 400, false),
            face("Cre Serif", 700, false),
            face("Cre Serif", 900, false),
            regular_italic,
            bold_italic,
            face("Other", 700, false),
        ];
        // The weight slider may ask for 900, so every face file is listed.
        let all = family_face_paths(&faces, "cre serif");
        assert_eq!(all.len(), 5);
        assert!(
            all.iter()
                .all(|path| path.to_string_lossy().contains("Cre Serif"))
        );
        // Fallbacks only need regular/bold, upright/italic; 900 is not one.
        let styles = family_style_paths(&faces, "Cre Serif");
        assert_eq!(styles.len(), 4);
        assert!(
            !styles
                .iter()
                .any(|path| path.to_string_lossy().contains("900"))
        );

        // A regular-only family has one file for every requested style.
        let solo = vec![face("Cre Solo", 400, false)];
        assert_eq!(family_face_paths(&solo, "Cre Solo").len(), 1);
        assert_eq!(family_style_paths(&solo, "Cre Solo").len(), 1);
        assert!(family_face_paths(&solo, "Missing").is_empty());
    }

    #[test]
    fn registering_a_file_twice_adds_it_once() {
        let dir = std::env::temp_dir().join("cre-font-registry");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Tiny.ttf");
        std::fs::write(
            &path,
            tiny_font(&[(1, "Cre Tiny"), (2, "Regular"), (4, "Cre Tiny Regular")]),
        )
        .unwrap();
        let mut registry = FontRegistry::default();
        assert_eq!(registry.register_file(&path), 1);
        assert_eq!(registry.register_file(&path), 0);
        assert_eq!(registry.faces().len(), 1);
        assert_eq!(registry.families(), ["Cre Tiny"]);
        assert!(registry.resolve("cre tiny", false, false).is_some());
    }

    #[test]
    fn regularize_fills_the_missing_regular_and_bold_slots() {
        let mut registry = FontRegistry {
            faces: vec![
                // Light and black, with no regular or bold face at all: the
                // closest faces are relabelled 400/700.
                face("Cre Weightless", 300, false),
                face("Cre Weightless", 800, false),
                face("Cre Exact", 400, false),
                face("Cre Exact", 700, false),
            ],
            bias: Default::default(),
        };
        let updates = registry.regularize_weights();
        assert_eq!(updates.len(), 2, "only the weightless family needs one");
        assert!(
            updates
                .iter()
                .all(|update| update.family == "Cre Weightless")
        );
        assert!(
            updates
                .iter()
                .any(|update| update.old == 300 && update.new == 400)
        );
        assert!(
            updates
                .iter()
                .any(|update| update.old == 800 && update.new == 700)
        );
        // The reader now finds a regular and a bold face.
        assert_eq!(
            registry
                .resolve("Cre Weightless", false, false)
                .map(|f| f.weight),
            Some(400)
        );
        assert_eq!(
            registry
                .resolve("Cre Weightless", true, false)
                .map(|f| f.weight),
            Some(700)
        );
        // The exact family is untouched.
        assert_eq!(
            registry.resolve("Cre Exact", true, false).map(|f| f.weight),
            Some(700)
        );
        assert!(registry.regularize_weights().is_empty(), "idempotent");
    }

    #[test]
    fn a_preferred_family_sorts_first() {
        let mut registry = FontRegistry {
            faces: vec![face("Cre Sans", 400, false), face("Cre Serif", 400, false)],
            bias: Default::default(),
        };
        assert_eq!(registry.families(), ["Cre Sans", "Cre Serif"]);
        registry.set_bias("Cre Serif", 1, true);
        assert_eq!(registry.families(), ["Cre Serif", "Cre Sans"]);
        registry.set_bias("Cre Serif", 0, true);
        assert_eq!(registry.families(), ["Cre Sans", "Cre Serif"]);
    }

    #[test]
    fn family_names_and_weights_are_deduplicated() {
        let faces = vec![
            face("Cre Serif", 400, false),
            face("Cre Serif", 700, false),
            face("Cre Sans", 400, false),
        ];
        let mut sorted = faces.clone();
        sort_font_faces(&mut sorted);
        assert_eq!(family_names(&sorted), ["Cre Sans", "Cre Serif"]);
        assert_eq!(available_weights(&sorted, "cre serif"), [400, 700]);
        assert!(available_weights(&sorted, "Missing").is_empty());
    }
}
