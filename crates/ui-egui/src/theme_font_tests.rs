// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system's fallback faces behind the interface's fonts (#217, #452).

use std::path::PathBuf;

use egui::FontFamily;

use super::{Cjk, FALLBACK_FACES, FALLBACK_FONTS_MAX, GEORGIAN_FACES, SystemFont, font_definitions, font_definitions_with, is_font, with_extra_face};

/// A font that is certainly one: the bundled Inter, standing in for a system's face.
const A_FONT: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");

/// Text in the scripts the bundled fonts lack: Chinese and Hebrew.
const OTHER_SCRIPTS: &str = "Inbox 斯洛文尼亚发票 שלום";

/// A folder to stand in for a system's fonts folders, removed when dropped.
struct FontsDir(PathBuf);

impl FontsDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mailcraft-fallback-fonts-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        FontsDir(dir)
    }
    fn put(&self, file: &str, bytes: &[u8]) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    fn dirs(&self) -> Vec<PathBuf> {
        vec![self.0.clone()]
    }
}

impl Drop for FontsDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `face` as the one face of a collection (`ttcf`): the collection's header, then the face with
/// its tables' offsets counted from the start of the collection.
fn collection(face: &[u8]) -> Vec<u8> {
    let mut out = b"ttcf".to_vec();
    out.extend(0x0001_0000u32.to_be_bytes());
    out.extend(1u32.to_be_bytes());
    out.extend(16u32.to_be_bytes());
    let mut face = face.to_vec();
    let tables = usize::from(u16::from_be_bytes([face[4], face[5]]));
    for i in 0..tables {
        let at = 12 + i * 16 + 8;
        let offset = u32::from_be_bytes(face[at..at + 4].try_into().unwrap()) + 16;
        face[at..at + 4].copy_from_slice(&offset.to_be_bytes());
    }
    out.extend(face);
    out
}

/// Lay out text of other scripts in every family `fonts` has: egui panics on font data it cannot
/// open.
fn draws(fonts: egui::FontDefinitions) {
    let families: Vec<FontFamily> = fonts.families.keys().cloned().collect();
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
    ctx.run_ui(egui::RawInput::default(), |ui| {
        for family in &families {
            let font = egui::FontId::new(12.0, family.clone());
            let width = ui.painter().layout_no_wrap(OTHER_SCRIPTS.to_string(), font, egui::Color32::WHITE).size().x;
            assert!(width > 20.0);
        }
    })
    .drop_without_applying_deltas();
}

fn fallback_names(fonts: &egui::FontDefinitions) -> Vec<&String> {
    fonts.font_data.keys().filter(|name| name.starts_with("SystemFallback")).collect()
}

/// A fallback face found in a fonts folder, however deep and however its name is cased, goes
/// behind every other font of every family, so that what those draw doesn't change.
#[test]
fn a_fallback_face_goes_behind_every_other_font() {
    let dir = FontsDir::new("behind");
    dir.put("noto/hebrew/Hebrew-Face.TTF", A_FONT);
    let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["missing.ttf", "hebrew-face.ttf"]]);
    assert_eq!(system.fallback_count(), 1);
    assert!(!system.is_present(), "a fallback face is not the interface's own font");
    let fonts = font_definitions_with(&system);
    assert_eq!(fallback_names(&fonts), ["SystemFallback0"]);
    for (family, faces) in &fonts.families {
        assert_eq!(faces.last().map(String::as_str), Some("SystemFallback0"), "{family:?}");
        // What came before is as it was without it.
        let without = font_definitions_with(&SystemFont::none());
        assert_eq!(&faces[..faces.len() - 1], without.families[family].as_slice(), "{family:?}");
    }
    let proportional = &fonts.families[&FontFamily::Proportional];
    assert_eq!(proportional.first().map(String::as_str), Some("Inter"));
    assert_eq!(proportional.get(proportional.len() - 2).map(String::as_str), Some("Mono"));
    draws(fonts);
}

/// #217: a collection of faces (`ttcf`, as Chinese, Japanese and Korean faces come) is read by
/// its first face, and egui draws with it; a collection that isn't one is left out.
#[test]
fn a_collection_is_read_by_its_first_face() {
    let ttc = collection(A_FONT);
    assert!(is_font(&ttc));
    let no_faces = [&ttc[..8], &0u32.to_be_bytes(), &ttc[12..]].concat();
    assert!(!is_font(&no_faces));
    let past_the_end = [&ttc[..12], &u32::MAX.to_be_bytes(), &ttc[16..]].concat();
    assert!(!is_font(&past_the_end));
    assert!(!is_font(&ttc[..ttc.len() / 2]), "cut off inside its tables");
    assert!(!is_font(&ttc[..14]), "cut off in its header");

    let dir = FontsDir::new("collection");
    dir.put("NotoSansCJK-Regular.ttc", &ttc);
    let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["NotoSansCJK-Regular.ttc"]]);
    assert_eq!(system.fallback_count(), 1);
    draws(font_definitions_with(&system));
}

/// A face too big, or a file that isn't a font, is passed over for the next face of its script,
/// and with none left the fonts are as they are without a fallback; never a panic.
#[test]
fn a_face_too_big_or_not_a_font_is_passed_over() {
    let dir = FontsDir::new("passed-over");
    dir.put("text.ttf", b"This is not a font, whatever it is called.");
    dir.put("empty.ttf", b"");
    dir.put("big.ttc", &collection(A_FONT));
    dir.put("good.ttf", A_FONT);
    std::fs::create_dir_all(dir.0.join("folder.ttf")).unwrap();
    let cap = A_FONT.len() as u64;
    let group: &[&str] = &["folder.ttf", "text.ttf", "empty.ttf", "big.ttc", "good.ttf"];
    let system = SystemFont::none().with_fallbacks_capped(&dir.dirs(), &[group], cap);
    assert_eq!(system.fallback_count(), 1);
    draws(font_definitions_with(&system));

    let none_good: &[&str] = &["folder.ttf", "text.ttf", "empty.ttf", "big.ttc"];
    let system = SystemFont::none().with_fallbacks_capped(&dir.dirs(), &[none_good], cap);
    assert_eq!(system.fallback_count(), 0);
    let fonts = font_definitions_with(&system);
    assert!(fallback_names(&fonts).is_empty());
    draws(fonts);

    // Folders that aren't there.
    let missing = vec![dir.0.join("no-such-folder"), PathBuf::new()];
    assert_eq!(SystemFont::none().with_fallbacks_from(&missing, &[group]).fallback_count(), 0);
}

/// A face that covers several scripts is read once, no more than so many faces are read, and the
/// walk goes only so deep and follows no link to a folder.
#[test]
fn faces_are_read_once_and_only_so_many() {
    let dir = FontsDir::new("once");
    dir.put("same.ttf", A_FONT);
    dir.put("other.ttf", A_FONT);
    let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["same.ttf"], &["same.ttf", "other.ttf"], &["other.ttf"]]);
    // The second script is covered by the first's face, and the third has its own.
    assert_eq!(system.fallback_count(), 2);

    let names: Vec<String> = (0..FALLBACK_FONTS_MAX + 4).map(|i| format!("face{i}.ttf")).collect();
    for name in &names {
        dir.put(name, A_FONT);
    }
    let groups: Vec<Vec<&str>> = names.iter().map(|name| vec![name.as_str()]).collect();
    let groups: Vec<&[&str]> = groups.iter().map(Vec::as_slice).collect();
    let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), &groups);
    assert_eq!(system.fallback_count(), FALLBACK_FONTS_MAX);
    draws(font_definitions_with(&system));

    dir.put("1/2/3/4/shallow.ttf", A_FONT);
    dir.put("1/2/3/4/5/deep.ttf", A_FONT);
    assert_eq!(SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["shallow.ttf"]]).fallback_count(), 1);
    assert_eq!(SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["deep.ttf"]]).fallback_count(), 0);

    // A link back to the folder itself is not walked round and round.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&dir.0, dir.0.join("loop")).unwrap();
        assert_eq!(SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["same.ttf"]]).fallback_count(), 1);
    }
}

/// Whether every family of `fonts` has a glyph (not an empty box) for each of `chars`.
fn has_glyphs(fonts: egui::FontDefinitions, chars: &[char]) -> bool {
    let families: Vec<FontFamily> = fonts.families.keys().cloned().collect();
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
    let mut all = true;
    ctx.run_ui(egui::RawInput::default(), |ui| {
        for family in &families {
            let font = egui::FontId::new(12.0, family.clone());
            all &= chars.iter().all(|c| ui.fonts_mut(|f| f.has_glyph(&font, *c)));
        }
    })
    .drop_without_applying_deltas();
    all
}

/// Noto Sans Georgian, which the browser build fetches (#1010): Mkhedruli and Mtavruli.
const NOTO_GEORGIAN: &[u8] = include_bytes!("../../../assets/fonts/NotoSansGeorgian-Regular.ttf");

/// "Georgia" in lower case and in capitals (Mtavruli, as the Launcher writes a heading).
const GEORGIAN: [char; 6] = ['ს', 'ა', 'ქ', 'ა', 'რ', 'თ'];
const MTAVRULI: [char; 4] = ['Ს', 'Ა', 'Ქ', 'Რ'];

/// Georgian is a script of its own among the fallbacks (#1010): the bundled fonts draw it as empty
/// boxes, and any face of this system's Georgian group, found in a fonts folder, draws it, behind
/// every other font and without changing what they draw.
#[test]
fn a_georgian_face_is_a_fallback_of_its_own() {
    assert!(FALLBACK_FACES.contains(&GEORGIAN_FACES));
    assert!(!GEORGIAN_FACES.is_empty());
    let none = font_definitions_with(&SystemFont::none());
    assert!(!has_glyphs(none.clone(), &GEORGIAN));
    for (i, name) in GEORGIAN_FACES.iter().enumerate() {
        let dir = FontsDir::new(&format!("georgian{i}"));
        dir.put(name, NOTO_GEORGIAN);
        let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), FALLBACK_FACES);
        assert_eq!(system.fallback_count(), 1, "{name}");
        let fonts = font_definitions_with(&system);
        assert!(has_glyphs(fonts.clone(), &GEORGIAN), "{name}");
        assert!(has_glyphs(fonts.clone(), &MTAVRULI), "{name}");
        for (family, faces) in &fonts.families {
            assert_eq!(&faces[..faces.len() - 1], none.families[family].as_slice(), "{family:?}");
        }
    }
}

/// The browser's face goes last in every family, text with it draws, and bytes that are no font
/// (a server's home page for a missing file) are refused instead of reaching egui.
#[test]
fn the_browsers_georgian_face_is_added_last_to_every_family() {
    let none = font_definitions_with(&SystemFont::none());
    assert!(is_font(NOTO_GEORGIAN));
    let fonts = with_extra_face(none.clone(), "NotoSansGeorgian", NOTO_GEORGIAN.to_vec()).expect("a font");
    for (family, faces) in &fonts.families {
        assert_eq!(faces.last().map(String::as_str), Some("NotoSansGeorgian"), "{family:?}");
        assert_eq!(&faces[..faces.len() - 1], none.families[family].as_slice(), "{family:?}");
    }
    assert!(has_glyphs(fonts.clone(), &GEORGIAN));
    assert!(has_glyphs(fonts.clone(), &MTAVRULI));
    // A second time changes nothing.
    let again = with_extra_face(fonts.clone(), "NotoSansGeorgian", NOTO_GEORGIAN.to_vec()).expect("a font");
    assert_eq!(again.families, fonts.families);
    assert!(with_extra_face(none, "NotoSansGeorgian", b"<!DOCTYPE html><html></html>".to_vec()).is_none());
}

/// Flatpak exposes host fonts in addition to the fonts in its runtime.
#[cfg(target_os = "linux")]
#[test]
fn linux_font_search_includes_flatpak_host_fonts() {
    let dirs = super::font_dirs();
    for path in ["/run/host/user-fonts", "/run/host/local-fonts", "/run/host/fonts"] {
        assert!(dirs.contains(&PathBuf::from(path)), "missing font directory {path}");
    }
}

/// A host can have just the upstream variable CJK collection installed.
#[cfg(all(not(windows), not(target_os = "macos"), not(target_arch = "wasm32")))]
#[test]
fn the_variable_noto_collection_is_a_system_fallback() {
    let dir = FontsDir::new("variable-noto");
    dir.put("noto/NotoSansCJK-VF.otf.ttc", &collection(A_FONT));
    let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), super::FALLBACK_FACES);
    assert_eq!(system.fallback_count(), 1);
    draws(font_definitions_with(&system));
}

/// What this system has, whatever that is, goes behind the other fonts and draws text in other
/// scripts: with real glyphs, where it has a face for Chinese, Japanese or Hebrew.
#[test]
fn the_fallbacks_of_this_system_draw() {
    // The bundled fonts alone draw Chinese and Hebrew as empty boxes, which the check sees.
    assert!(!has_glyphs(font_definitions_with(&SystemFont::none()), &['斯']));
    assert!(!has_glyphs(font_definitions_with(&SystemFont::none()), &['ש']));

    let system = SystemFont::load();
    let fonts = font_definitions();
    assert_eq!(fallback_names(&fonts).len(), system.fallback_count());
    draws(fonts.clone());
    // Windows keeps its faces in one folder, which `font_dirs` doesn't name.
    #[cfg(not(windows))]
    {
        let found = super::find_font_files(&super::font_dirs(), super::FALLBACK_FACES);
        // Only a face that can be read counts: one over the size cap or refused is left out, and
        // the program rightly draws boxes then.
        let has = |names: &[&str]| {
            names.iter().any(|name| found.get(&name.to_lowercase()).is_some_and(|path| super::read_font(path, super::FALLBACK_FONT_CAP).is_some()))
        };
        if super::FALLBACK_FACES.first().is_some_and(|chinese| has(chinese)) {
            assert!(has_glyphs(fonts.clone(), &['斯', '洛', '票']), "Chinese is drawn with {found:?}");
        }
        if has(&["NotoSansCJK-Regular.ttc"]) {
            assert!(has_glyphs(fonts.clone(), &['山', '田', 'の', 'ラ']), "Japanese is drawn with {found:?}");
        }
        if has(&["NotoSansHebrew-Regular.ttf", "DejaVuSans.ttf", "ArialHB.ttc", "arial.ttf"]) {
            assert!(has_glyphs(fonts, &['ש', 'ל', 'ו', 'ם']), "Hebrew is drawn with {found:?}");
        }
    }
}

/// A collection that says it holds more faces than the file has room for is refused: egui's font
/// reader finds no first face in it and egui panicked on it at every start (#217, review).
#[test]
fn a_collection_with_too_many_faces_is_refused() {
    let ttc = collection(A_FONT);
    let too_many = [&ttc[..8], &1_000_000u32.to_be_bytes(), &ttc[12..]].concat();
    assert!(!is_font(&too_many));
    // Room for the places of two faces, and only one there.
    let two = [&ttc[..8], &2u32.to_be_bytes(), &ttc[12..16]].concat();
    assert!(!is_font(&two));
    assert!(!is_font(&ttc[..20]), "cut off after its header");
    // A single face whose table directory runs past the end of the file.
    let mut directory_too_long = A_FONT.to_vec();
    directory_too_long[4..6].copy_from_slice(&u16::MAX.to_be_bytes());
    assert!(!is_font(&directory_too_long));
    assert!(!is_font(&A_FONT[..12]));

    // In the system's fonts folder, under the name of the face wanted: left out, never a panic.
    let dir = FontsDir::new("too-many");
    dir.put("NotoSansCJK-Regular.ttc", &too_many);
    dir.put("NotoSansHebrew-Regular.ttf", &directory_too_long);
    let groups: &[&[&str]] = &[&["NotoSansCJK-Regular.ttc"], &["NotoSansHebrew-Regular.ttf"]];
    let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), groups);
    assert_eq!(system.fallback_count(), 0);
    let fonts = font_definitions_with(&system);
    assert!(fallback_names(&fonts).is_empty());
    draws(fonts);
    // Nor as the system's own interface font.
    dir.put("segoeui.ttf", &too_many);
    let system = SystemFont::from_dir(&dir.0);
    assert!(!system.is_present());
    draws(font_definitions_with(&system));
}

/// Each fonts folder is looked through with its own count of entries: a crowded first folder
/// doesn't hide the faces of the next.
#[test]
fn a_crowded_folder_does_not_hide_the_next() {
    let crowded = FontsDir::new("crowded");
    for i in 0..=super::FONT_DIR_ENTRIES {
        std::fs::write(crowded.0.join(format!("{i}.txt")), b"").unwrap();
    }
    let next = FontsDir::new("next");
    next.put("wanted.ttf", A_FONT);
    let dirs = vec![crowded.0.clone(), next.0.clone()];
    assert_eq!(SystemFont::none().with_fallbacks_from(&dirs, &[&["wanted.ttf"]]).fallback_count(), 1);
}

/// #1870: with the interface in Japanese, the Japanese face goes in front of the system's fallback
/// faces in every family (the first of which may be a Chinese face), after everything else; out of
/// Japanese it is taken out again, and the fonts are as they were. Faces given after the first
/// frame (a message's fonts) stay.
#[test]
fn the_japanese_face_goes_in_front_of_the_fallbacks_only_in_japanese() {
    let dir = FontsDir::new("japanese-order");
    dir.put("chinese.ttc", &collection(A_FONT));
    let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["chinese.ttc"]]);
    let mut fonts = font_definitions_with(&system);
    fonts.font_data.insert("AMessage".into(), std::sync::Arc::new(egui::FontData::from_static(A_FONT)));
    fonts.families.insert(FontFamily::Name("font-a-message".into()), vec!["AMessage".into(), "SystemFallback0".into()]);
    let before = fonts.clone();
    let face = std::sync::Arc::new(egui::FontData::from_static(A_FONT));
    let jp = Some((Cjk::Japanese, &face));
    assert!(super::prefer_cjk(&mut fonts, jp));
    assert!(fonts.font_data.contains_key("SystemCjkJP"));
    for (family, faces) in &fonts.families {
        let japanese = faces.iter().position(|n| n == "SystemCjkJP").expect("the Japanese face");
        let chinese = faces.iter().position(|n| n == "SystemFallback0").expect("the fallback");
        assert_eq!(japanese + 1, chinese, "{family:?}");
        assert_eq!(faces.iter().filter(|n| *n == "SystemCjkJP").count(), 1, "{family:?}");
    }
    // Asked again, nothing changes and it is not put in twice.
    assert!(!super::prefer_cjk(&mut fonts, jp));
    assert!(fonts.families.values().all(|faces| faces.iter().filter(|n| *n == "SystemCjkJP").count() == 1));
    draws(fonts.clone());
    // Out of Japanese, the fonts are as they were, the face gone too.
    assert!(super::prefer_cjk(&mut fonts, None));
    assert_eq!(fonts.families, before.families);
    assert!(!fonts.font_data.contains_key("SystemCjkJP"));
    assert_eq!(fonts.font_data.keys().collect::<Vec<_>>(), before.font_data.keys().collect::<Vec<_>>());
    assert!(!super::prefer_cjk(&mut fonts, None), "nothing to take out");
}

/// #1870: the Japanese face is found by any of its names, however cased; on macOS the system's
/// folder names Hiragino with its voiced marks apart (NFD), and a copy may have them joined.
#[test]
fn the_japanese_face_is_found_by_its_file_name() {
    for (i, name) in super::JAPANESE_FACES.iter().enumerate() {
        let dir = FontsDir::new(&format!("japanese-face-{i}"));
        dir.put(&format!("deeper/{}", name.to_uppercase()), &collection(A_FONT));
        assert!(super::japanese_face_from(&dir.dirs()).is_some(), "{name}");
    }
    let empty = FontsDir::new("japanese-face-none");
    empty.put("chinese.ttc", &collection(A_FONT));
    assert!(super::japanese_face_from(&empty.dirs()).is_none());
}

/// #1870: the language changed while the window is open puts the Japanese face in and takes it out
/// of the fonts egui draws with, keeping a face given after the first frame (a message's); before
/// egui's first pass, when it has no fonts to look at, asking does nothing and doesn't panic.
#[test]
fn the_language_changed_while_open_puts_the_japanese_face_in_and_out() {
    let ctx = egui::Context::default();
    super::set_cjk_preferred(&ctx, Some(Cjk::Japanese));
    let pass = |ctx: &egui::Context| ctx.run_ui(egui::RawInput::default(), |_| {}).drop_without_applying_deltas();
    super::install_fonts_preferring(&ctx, None);
    pass(&ctx);
    assert!(super::cjk_preferred(&ctx).is_none());
    let mut fonts = ctx.fonts(|f| f.definitions().clone());
    fonts.font_data.insert("AMessage".into(), std::sync::Arc::new(egui::FontData::from_static(A_FONT)));
    fonts.families.insert(FontFamily::Name("font-a-message".into()), vec!["AMessage".into()]);
    ctx.set_fonts(fonts);
    pass(&ctx);
    let has_message = |ctx: &egui::Context| ctx.fonts(|f| f.definitions().families.contains_key(&FontFamily::Name("font-a-message".into())));
    let expected = super::cjk_face(&super::font_definitions(), Cjk::Japanese).is_some();
    super::set_cjk_preferred(&ctx, Some(Cjk::Japanese));
    pass(&ctx);
    assert_eq!(super::cjk_preferred(&ctx).is_some(), expected, "in Japanese, where this system has a Japanese face");
    assert!(has_message(&ctx));
    super::set_cjk_preferred(&ctx, None);
    pass(&ctx);
    assert!(super::cjk_preferred(&ctx).is_none());
    assert!(has_message(&ctx));
}

/// A collection of faces made up in code (#3358): the tables of the bundled Inter shared by all,
/// each face with a name table of its own that gives `names[i]` as the family. Not a real CJK
/// font: only its names, which are what the choice of a face reads.
fn named_collection(names: &[&str]) -> Vec<u8> {
    let be32 = |b: &[u8], at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap());
    let tables = usize::from(u16::from_be_bytes([A_FONT[4], A_FONT[5]]));
    let dir_len = 12 + tables * 16;
    let head = 12 + names.len() * 4;
    let shared = head + names.len() * dir_len; // where Inter's bytes go
    let mut names_at = shared + A_FONT.len();
    names_at += names_at.wrapping_neg() & 3;
    let name_table = |family: &str| {
        let utf16: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut t = vec![0, 0, 0, 1, 0, 18, 0, 3, 0, 1, 0x04, 0x09, 0, 1];
        t.extend((utf16.len() as u16).to_be_bytes());
        t.extend([0, 0]);
        t.extend(utf16);
        t.resize(t.len() + (t.len().wrapping_neg() & 3), 0);
        t
    };
    let name_tables: Vec<Vec<u8>> = names.iter().map(|n| name_table(n)).collect();
    let mut out = b"ttcf".to_vec();
    out.extend(0x0001_0000u32.to_be_bytes());
    out.extend((names.len() as u32).to_be_bytes());
    for i in 0..names.len() {
        out.extend(((head + i * dir_len) as u32).to_be_bytes());
    }
    let mut at = names_at;
    for table in &name_tables {
        let mut dir = A_FONT[..dir_len].to_vec();
        for t in 0..tables {
            let rec = 12 + t * 16;
            if &dir[rec..rec + 4] == b"name" {
                dir[rec + 8..rec + 12].copy_from_slice(&(at as u32).to_be_bytes());
                dir[rec + 12..rec + 16].copy_from_slice(&(table.len() as u32).to_be_bytes());
            } else {
                let offset = be32(&dir, rec + 8) as usize + shared;
                dir[rec + 8..rec + 12].copy_from_slice(&(offset as u32).to_be_bytes());
            }
        }
        out.extend(dir);
        at += table.len();
    }
    out.extend(A_FONT);
    out.resize(names_at, 0);
    for table in &name_tables {
        out.extend(table);
    }
    out
}

/// #3358: the face of a collection is found by the family its name table gives, whatever its
/// place; no match, a font of one face, or bytes that are not a font mean no choice (the first
/// face, as before).
#[test]
fn a_cjk_face_is_found_by_its_name_not_its_place() {
    let jp_first = named_collection(&["Noto Sans CJK JP", "Noto Sans CJK KR", "Noto Sans CJK SC", "Noto Sans CJK TC", "Noto Sans CJK HK"]);
    for (region, at) in [(Cjk::Japanese, 0), (Cjk::Korean, 1), (Cjk::SimplifiedChinese, 2), (Cjk::TraditionalChinese, 3), (Cjk::HongKong, 4)] {
        assert_eq!(super::cjk_face_index(&jp_first, region.tag()), Some(at), "{region:?}");
    }
    // Another order, and a family that is not Noto's.
    let other = named_collection(&["Source Han Sans SC", "Source Han Sans JP", "Some Sans"]);
    assert_eq!(super::cjk_face_index(&other, "JP"), Some(1));
    assert_eq!(super::cjk_face_index(&other, "SC"), Some(0));
    assert_eq!(super::cjk_face_index(&other, "KR"), None);
    // The letters must be a word of the name: "SCRIPT" is not "SC".
    assert_eq!(super::cjk_face_index(&named_collection(&["Sans SCRIPT"]), "SC"), None);
    // One face, junk, cut off, empty.
    assert_eq!(super::cjk_face_index(A_FONT, "SC"), None);
    assert_eq!(super::cjk_face_index(b"ttcf\0\x01\0\0\xff\xff\xff\xff", "SC"), None);
    assert_eq!(super::cjk_face_index(&jp_first[..jp_first.len() / 2], "SC"), None);
    assert_eq!(super::cjk_face_index(&[], "SC"), None);
}

/// #3358: with the interface in Chinese, the Chinese face of the collection is put in front of the
/// fallbacks, sharing the collection's bytes (read once), and the first face stays for the rest;
/// out of Chinese it is gone again. A system with no collection, or none with that region, is left
/// as it was.
#[test]
fn the_chinese_face_of_a_collection_goes_in_front_of_the_fallbacks() {
    let dir = FontsDir::new("chinese-face");
    dir.put("NotoSansCJK-Regular.ttc", &named_collection(&["Noto Sans CJK JP", "Noto Sans CJK KR", "Noto Sans CJK SC"]));
    let system = SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["NotoSansCJK-Regular.ttc"]]);
    let mut fonts = font_definitions_with(&system);
    let before = fonts.clone();
    let face = super::cjk_face(&fonts, Cjk::SimplifiedChinese).expect("the SC face");
    assert_eq!(face.index, 2);
    let fallback = &fonts.font_data["SystemFallback0"];
    assert_eq!(fallback.index, 0, "the fallback itself is as it was");
    assert!(std::sync::Arc::ptr_eq(&face.font, &fallback.font), "the bytes are shared, not read again");
    assert!(super::prefer_cjk(&mut fonts, Some((Cjk::SimplifiedChinese, &face))));
    for (family, faces) in &fonts.families {
        let chinese = faces.iter().position(|n| n == "SystemCjkSC").expect("the Chinese face");
        assert_eq!(faces.get(chinese + 1).map(String::as_str), Some("SystemFallback0"), "{family:?}");
    }
    draws(fonts.clone());
    // Another region replaces it, not joins it.
    let korean = super::cjk_face(&fonts, Cjk::Korean).unwrap();
    assert!(super::prefer_cjk(&mut fonts, Some((Cjk::Korean, &korean))));
    assert!(fonts.families.values().all(|f| f.iter().filter(|n| n.starts_with(super::CJK_FACE)).count() == 1));
    assert!(super::prefer_cjk(&mut fonts, None));
    assert_eq!(fonts.families, before.families);
    assert_eq!(fonts.font_data.keys().collect::<Vec<_>>(), before.font_data.keys().collect::<Vec<_>>());
    // No Traditional (Hong Kong) face in this collection: nothing to put in.
    assert!(super::cjk_face(&before, Cjk::HongKong).is_none());
    // A font of one face: nothing to choose.
    let dir = FontsDir::new("chinese-single");
    dir.put("wanted.ttf", A_FONT);
    let single = font_definitions_with(&SystemFont::none().with_fallbacks_from(&dir.dirs(), &[&["wanted.ttf"]]));
    assert!(super::cjk_face(&single, Cjk::SimplifiedChinese).is_none());
}

/// #3358: the region comes from the interface language when that is Chinese or Japanese, else from
/// the system's locale; any other language leaves the fonts as they were.
#[test]
fn the_region_follows_the_language_then_the_locale() {
    use mailcraft_i18n::Lang;
    for (locale, region) in [
        ("zh_CN.UTF-8", Cjk::SimplifiedChinese),
        ("zh", Cjk::SimplifiedChinese),
        ("zh-Hans-SG", Cjk::SimplifiedChinese),
        ("zh_TW", Cjk::TraditionalChinese),
        ("zh-Hant", Cjk::TraditionalChinese),
        ("zh_HK.UTF-8", Cjk::HongKong),
        ("zh-Hant-HK", Cjk::HongKong),
        ("ja_JP", Cjk::Japanese),
        ("ko-KR", Cjk::Korean),
    ] {
        assert_eq!(Cjk::from_locale(locale), Some(region), "{locale}");
    }
    for locale in ["", "en_US", "fr_FR.UTF-8", "zhx", "C"] {
        assert_eq!(Cjk::from_locale(locale), None, "{locale}");
    }
    assert_eq!(Cjk::wanted(Lang::ChineseSimplified, Some("zh_TW")), Some(Cjk::SimplifiedChinese));
    assert_eq!(Cjk::wanted(Lang::Japanese, Some("zh_TW")), Some(Cjk::Japanese));
    assert_eq!(Cjk::wanted(Lang::English, Some("zh_TW")), Some(Cjk::TraditionalChinese));
    assert_eq!(Cjk::wanted(Lang::English, Some("en_GB")), None);
    assert_eq!(Cjk::wanted(Lang::French, None), None);
}

/// #3358: a static font is drawn as it is; a variable one with a weight axis, where this system
/// has one, at the regular weight.
#[test]
fn a_variable_font_is_drawn_at_the_regular_weight() {
    let tweak = |data: egui::FontData| data.tweak.coords;
    assert_eq!(tweak(super::regular_weight(egui::FontData::from_static(A_FONT))), egui::epaint::text::VariationCoords::default());
    // (Windows keeps its faces in one folder, which `font_dirs` doesn't name.)
    #[cfg(not(windows))]
    {
        let found = super::find_font_files(&super::font_dirs(), &[&["Cantarell-VF.otf", "42dotSans[wght].ttf", "NotoSansCJK-VF.ttc"]]);
        for path in found.values() {
            let Some(bytes) = super::read_font(path, super::FALLBACK_FONT_CAP) else { continue };
            let data = egui::FontData::from_owned(bytes);
            let Some(axis) = data.variation_axes().into_iter().find(|a| a.tag.to_be_bytes() == *b"wght") else { continue };
            let want = egui::epaint::text::VariationCoords::new([(b"wght", 400.0_f32.clamp(axis.range.min, axis.range.max))]);
            assert_eq!(tweak(super::regular_weight(data)), want, "{path:?}");
        }
    }
}
