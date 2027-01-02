// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The text parts of a message put together as its body, in their order (RFC 2046 §5.1.3): Apple
//! Mail writes a text, a file, a text, a file and a text as so many parts of one
//! `multipart/mixed`. A part that the body can't show whole is listed as a file besides, so that
//! nothing of a message is lost.

use std::collections::{HashMap, HashSet};

use mailcraft_html as html;

use crate::Attachment;

/// The most bytes of text read, for one message, to look for its parts in the plain version of it,
/// and again to look for them in the body. What there is no room left to look for is taken as not
/// there.
pub(crate) const MAX_SEARCHED: usize = 16 * html::MAX_INPUT;

/// The most bytes of HTML laid out, for one message, to tell what its parts show and hide, each as
/// often as it is laid out ([`work`]). A part there is no room left to read is listed as a file.
pub(crate) const MAX_LAID_OUT: usize = 8 * html::MAX_INPUT;

/// One text part, or one version of a `multipart/alternative`.
struct Piece {
    /// Its plain text. Empty beside HTML when the text of a piece before it says the same.
    text: Option<String>,
    html: Option<String>,
    /// What a plain text that was made HTML said, for the version around its own.
    plain: Option<String>,
    /// The part as a file, and its place.
    file: (Place, Attachment),
    /// It has a file name of its own (one that Exchange made up, [`is_exchange_name`]).
    named: bool,
    /// Its HTML was made of a text longer than the pane reads, and hasn't all of it.
    cut: bool,
}

/// The place of a text part among the files: how many of them stand before it, and how many text
/// parts.
type Place = (usize, usize);

/// The text parts found by a walk over a message.
#[derive(Default)]
pub(crate) struct Pieces {
    list: Vec<Piece>,
    /// How many there were where the multipart being read starts.
    start: usize,
    /// How many were added in all.
    added: usize,
    /// Text parts to list as files.
    listed: Vec<(Place, Attachment)>,
    /// How many bytes were read so far to look for parts in another text (at most [`MAX_SEARCHED`]).
    pub(crate) searched: usize,
    /// How many bytes were laid out so far (at most [`MAX_LAID_OUT`]).
    pub(crate) laid_out: usize,
}

/// Whether `name` is one that Exchange gives a text part that came without a name, for a part of
/// `media_type`: `ATT`, five or more digits, and the extension of its type (`ATT00001.htm`).
///
/// Exchange writes such a part with that name, a size and dates, and marks it `attachment`,
/// whatever its sender marked. (That is from public descriptions of such messages. It has not been
/// checked on a real one.)
pub(crate) fn is_exchange_name(name: &str, media_type: &str) -> bool {
    let Some((stem, extension)) = name.trim().rsplit_once('.') else { return false };
    let digits = stem.get(..3).filter(|s| s.eq_ignore_ascii_case("att")).and_then(|_| stem.get(3..)).unwrap_or_default();
    let fits = match media_type {
        "text/plain" => extension.eq_ignore_ascii_case("txt"),
        "text/html" => extension.eq_ignore_ascii_case("htm") || extension.eq_ignore_ascii_case("html"),
        _ => false,
    };
    fits && digits.len() >= 5 && digits.bytes().all(|b| b.is_ascii_digit())
}

impl Pieces {
    /// A multipart starts here: what [`Pieces::leave`] takes back.
    pub fn enter(&mut self) -> usize {
        std::mem::replace(&mut self.start, self.list.len())
    }

    pub fn leave(&mut self, start: usize) {
        self.start = start;
    }

    /// Whether the multipart being read has a text part already.
    pub fn has_text_here(&self) -> bool {
        self.list.len() > self.start
    }

    /// The pieces the multipart being read has so far, taken out: one version of a
    /// `multipart/alternative`.
    pub fn take_version(&mut self) -> Version {
        Version(self.list.split_off(self.start.min(self.list.len())))
    }

    /// Add the text part `text`, which is HTML or plain text. `file`: the part as a file, and how
    /// many files stand before it.
    pub fn add(&mut self, text: String, is_html: bool, named: bool, (before, file): (usize, Attachment)) {
        // Exchange makes parts of nothing but an empty line too. (Only one that shows nothing,
        // hides no words and has no picture is left out.)
        if named && if is_html { self.may_lay_out(&text) && shows_nothing(&text) } else { text.trim().is_empty() } {
            return;
        }
        let (text, html) = if is_html { (None, Some(text)) } else { (Some(text), None) };
        self.list.push(Piece { text, html, plain: None, file: ((before, self.added), file), named, cut: false });
        self.added = self.added.saturating_add(1);
    }

    /// Add the versions of a `multipart/alternative`: its first with HTML, and the text of its
    /// first without. The others are the same message again; their parts with a file name are
    /// listed as files.
    pub fn choose(&mut self, versions: Vec<Version>) {
        let (mut rich, mut plain) = (None, None);
        for Version(version) in versions.into_iter().filter(|v| !v.0.is_empty()) {
            let slot = if version.iter().any(|p| p.html.is_some()) { &mut rich } else { &mut plain };
            match slot {
                None => *slot = Some(version),
                Some(_) => self.list_named(version),
            }
        }
        let Some(mut rich) = rich else {
            self.list.extend(plain.unwrap_or_default());
            return;
        };
        if let Some(plain) = plain {
            let said = plain.iter().filter_map(|p| p.text.as_deref()).fold(String::new(), append);
            self.list_named(plain);
            if !said.trim().is_empty() {
                // (The parts stand in the order of the plain version, as a rule: each is looked for
                // after the one before, then in all of it. By its words: its lines may end elsewhere.)
                let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
                let words = flat(&said);
                let mut rest = words.as_str();
                for piece in &mut rich {
                    let text = piece.text.take().unwrap_or_default();
                    let is_plain = piece.html.is_none() || piece.plain.is_some();
                    let own = piece.plain.take().unwrap_or(text);
                    // Text the plain version doesn't have (a list's footer beside the HTML) is
                    // said after it.
                    let mut more = false;
                    if is_plain {
                        let own = flat(&own);
                        match self.after(rest, &own, true).or_else(|| self.after(&words, &own, true)) {
                            Some(after) => rest = after,
                            None => more = true,
                        }
                    }
                    if piece.html.is_none() {
                        let written = html::from_text(&own);
                        piece.cut = written.len() > html::MAX_INPUT || Shown::of_part(None, Some(&own)).cut;
                        piece.html = Some(written);
                    }
                    piece.text = Some(if more { own.clone() } else { String::new() });
                    piece.plain = is_plain.then_some(own);
                }
                if let Some(first) = rich.first_mut() {
                    first.text = Some(append(said, first.text.as_deref().unwrap_or_default()));
                }
            }
        }
        self.list.extend(rich);
    }

    /// What stands after `part` in `text`, with `words` only where it doesn't begin or end inside a
    /// word. `None` when it isn't there, or there is no room left to look so far ([`MAX_SEARCHED`]).
    fn after<'a>(&mut self, text: &'a str, part: &str, words: bool) -> Option<&'a str> {
        let room = text.floor_char_boundary(MAX_SEARCHED.saturating_sub(self.searched));
        let looked = text.get(..room).unwrap_or_default();
        let (mut from, mut end) = (0usize, None);
        while let Some(at) = looked.get(from..).and_then(|t| t.find(part)).map(|at| from.saturating_add(at)) {
            let after = at.saturating_add(part.len());
            if !words || !(in_word(text, at) || in_word(text, after)) {
                end = Some(after);
                break;
            }
            // (The next may begin inside this one. Each look costs `part` over again, which counts.)
            from = looked.ceil_char_boundary(at.saturating_add(1));
            self.searched = self.searched.saturating_add(part.len());
            if part.is_empty() || self.searched >= MAX_SEARCHED {
                break;
            }
        }
        self.searched = self.searched.saturating_add(end.unwrap_or(room));
        end.and_then(|end| text.get(end..))
    }

    /// Whether there is room left to lay `html` out, which is then taken.
    fn may_lay_out(&mut self, html: &str) -> bool {
        let after = self.laid_out.saturating_add(work(html));
        if after > MAX_LAID_OUT {
            return false;
        }
        self.laid_out = after;
        true
    }

    fn list_named(&mut self, version: Vec<Piece>) {
        self.listed.extend(version.into_iter().filter(|p| p.named).map(|p| p.file));
    }

    /// The text and the HTML of the body, of the pieces in order. When any of them is HTML the
    /// body is, with the plain ones written in it. The text is `None` when it is that of the HTML:
    /// when all is HTML, or the HTML doesn't show every part whole, or shows more than the text has (words
    /// that the style sheet of one part hides in another must not be in the text as if they were
    /// shown, and those it shows must be).
    pub fn join(&mut self) -> (Option<String>, Option<String>) {
        let mut pieces = std::mem::take(&mut self.list);
        // (What the versions used up must not make parts that the body shows look lost.)
        self.searched = 0;
        let blank = |p: &Piece| p.html.is_none() && p.text.as_deref().is_none_or(|t| t.trim().is_empty());
        if pieces.iter().all(blank) {
            pieces.truncate(1);
        } else {
            pieces.retain(|p| !blank(p));
        }
        if pieces.len() < 2 {
            let Some(piece) = pieces.pop() else { return (None, None) };
            if piece.named && (piece.cut || Shown::of_part(piece.html.as_deref(), piece.text.as_deref()).cut) {
                self.listed.push(piece.file);
            }
            return (piece.text, piece.html);
        }
        if pieces.iter().all(|p| p.html.is_none()) {
            return (Some(self.join_plain(pieces)), None);
        }
        let any_text = pieces.iter().any(|p| p.text.is_some());
        let styled = pieces.iter().filter(|p| p.html.as_deref().is_some_and(has_style_sheet)).count();
        let (mut text, mut all) = (String::new(), String::new());
        let mut seen = Vec::new();
        let (mut later, mut after_html, mut ended, mut all_in) = (0usize, false, false, true);
        for piece in pieces {
            let is_html = piece.html.is_some();
            // (`from_text` reads as much of a text as the pane does; more than that is a file.)
            let cut = piece.cut || (!is_html && Shown::of_part(None, piece.text.as_deref()).cut);
            let part = piece.html.unwrap_or_else(|| html::from_text(piece.text.as_deref().unwrap_or_default()));
            // (A text written as HTML is longer: what its marks and signs became counts too.)
            let cut = cut || (!is_html && part.len() > html::MAX_INPUT);
            let gap = match is_html && after_html {
                true if ended => "\n",
                true => "<div></div>\n",
                false => "",
            };
            // (What follows the first part is read twice, here and in the body: no more of it than
            // the pane reads of a body, whose pictures aren't counted with its text.)
            let size = all.len().saturating_add(gap.len()).saturating_add(part.len());
            let is_later = !seen.is_empty();
            let too_long = is_later && (cut || later > html::MAX_INPUT || size > html::MAX_INPUT_WITH_PICTURES);
            // (The first is the body, whatever it takes.)
            let fits = !too_long && (self.may_lay_out(&part) || !is_later);
            // (One that doesn't fit takes no room from a shorter one after it.)
            let read = fits.then(|| html::measured(&part)).filter(|(_, length)| {
                let with = later.saturating_add(if is_later { *length } else { 0 });
                let fits = with <= html::MAX_INPUT;
                if fits {
                    later = with;
                }
                fits
            });
            let Some((blocks, length)) = read else {
                self.listed.push(piece.file);
                all_in = false;
                continue;
            };
            let mut shown = Shown::of(&blocks, length);
            shown.hidden = html::text_and_hidden(&part).1;
            // (Another part's style sheet may hide for good what this one shows a narrow pane or a dark
            // one alone: not told, so it is a file besides.)
            let others_styled = styled > usize::from(has_style_sheet(&part));
            shown.cut = cut || (piece.named && shown.cut) || (is_html && others_styled && looks_otherwise(&part, &shown));
            if any_text {
                let own = piece.text.unwrap_or_else(|| html::blocks_to_text(&blocks));
                text = append(text, &own);
            }
            all.push_str(gap);
            all.push_str(&part);
            // (Told from the part alone: one of white space leaves it as it was.)
            ended = if part.trim().is_empty() { ended || !gap.is_empty() } else { ends_a_block(&part) };
            after_html = is_html;
            seen.push((shown, piece.file));
        }
        let mut shown = Shown::of_part(Some(&all), None);
        let mut more = false;
        if seen.iter().any(|(part, _)| !part.hidden.is_empty()) {
            // (Another part's style sheet may show what a part hides: its words are there then too.)
            let (words, hidden) = html::text_and_hidden(&all);
            if shown.words.len() > seen.iter().map(|(part, _)| part.words.len()).sum() {
                // (In their order: a word said elsewhere doesn't stand for one that the HTML has here.)
                let mut said = text.split_whitespace();
                more = !words.split_whitespace().all(|word| said.any(|other| other == word));
            }
            shown.hidden = format!("{words} {hidden}");
        }
        let whole = self.list_missing(&shown, seen);
        ((any_text && all_in && whole && !more).then_some(text), Some(all))
    }

    fn join_plain(&mut self, pieces: Vec<Piece>) -> String {
        let mut all = String::new();
        let mut seen = Vec::new();
        for piece in pieces {
            let own = piece.text.unwrap_or_default();
            // (With the blank line between them, [`append`].)
            if !seen.is_empty() && all.len().saturating_add(own.len()).saturating_add(2) > html::MAX_INPUT {
                self.listed.push(piece.file);
                continue;
            }
            let mut shown = Shown::of_part(None, Some(&own));
            shown.cut &= piece.named;
            seen.push((shown, piece.file));
            all = append(all, &own);
        }
        self.list_missing(&Shown::of_part(None, Some(&all)), seen);
        all
    }

    /// List as files the parts of which `body` doesn't show all the words and pictures, in their
    /// order: past the most the pane reads, or taken in by HTML that another part left open (a
    /// comment, an element its style sheet hides). Those too of which it doesn't keep the hidden
    /// words, which are for the owner's search. And those longer than the pane reads. Whether
    /// the body shows all that the parts do.
    fn list_missing(&mut self, body: &Shown, parts: Vec<(Shown, (Place, Attachment))>) -> bool {
        // (Which part a picture of the body is of isn't told: with one short, all that have it are listed.)
        let mut short: HashMap<&str, usize> = HashMap::new();
        for picture in parts.iter().flat_map(|(part, _)| &part.pictures) {
            let n = short.entry(picture).or_default();
            *n = n.saturating_add(1);
        }
        for picture in &body.pictures {
            if let Some(n) = short.get_mut(picture.as_str()) {
                *n = n.saturating_sub(1);
            }
        }
        let short: HashSet<String> = short.into_iter().filter(|(_, n)| *n > 0).map(|(picture, _)| picture.to_owned()).collect();
        let hidden: HashSet<&str> = body.hidden.split_whitespace().collect();
        let mut rest = body.words.as_str();
        let mut whole = true;
        for (part, file) in parts {
            let at = self.after(rest, &part.words, false);
            rest = at.unwrap_or(rest);
            // (Word by word: each look of the message has hidden words of its own, one after another.)
            let kept = part.hidden.split_whitespace().all(|word| hidden.contains(word));
            let shown = at.is_some() && kept && !part.pictures.iter().any(|picture| short.contains(picture));
            whole &= shown;
            if !shown || part.cut {
                self.listed.push(file);
            }
        }
        whole
    }

    /// `files` with the text parts that are listed as files each put in its place.
    pub fn with_listed(&mut self, mut files: Vec<Attachment>) -> Vec<Attachment> {
        let mut listed = std::mem::take(&mut self.listed);
        listed.sort_by_key(|(at, _)| *at);
        // (From the last, so that the places before it stay as they were counted.)
        for ((at, _), file) in listed.into_iter().rev() {
            files.insert(at.min(files.len()), file);
        }
        files
    }
}

/// One version of a `multipart/alternative`.
pub(crate) struct Version(Vec<Piece>);

/// What the reading pane shows of a part or a body.
#[derive(Default)]
struct Shown {
    /// Its text without the white space, and without the marks the pane adds (of a list, a quote, a
    /// table), which depend on what is around it.
    words: String,
    /// The words it hides, where they are asked for; of the whole body, those it shows as well.
    hidden: String,
    /// The address of each picture, and the size of one written into it, whose address is only its type.
    pictures: Vec<String>,
    /// It is longer than the pane reads, or lays out.
    cut: bool,
}

impl Shown {
    /// What is shown of a text of `length` bytes besides its pictures, read as `blocks`.
    fn of(blocks: &[html::Block], length: usize) -> Shown {
        let drawn = html::images(blocks).into_iter().filter_map(|b| match &b.kind {
            html::BlockKind::Image { src, width, height, .. } if src.starts_with("data:") => Some(format!("{src} {width:?} {height:?}")),
            html::BlockKind::Image { src, .. } => Some(src.clone()),
            _ => None,
        });
        let pictures = drawn.chain(html::bg_pictures(blocks).into_iter().map(|behind| format!("behind {}", behind.src))).collect();
        let mut shown = Shown { pictures, ..Shown::default() };
        let count = shown.read(blocks);
        shown.cut = length > html::MAX_INPUT || count >= html::MAX_BLOCKS;
        shown
    }

    /// What is shown of a part by itself: its HTML, or its text when it has none.
    fn of_part(html: Option<&str>, text: Option<&str>) -> Shown {
        match (html, text) {
            (Some(html), _) => {
                let (blocks, length) = html::measured(html);
                Shown::of(&blocks, length)
            }
            (None, text) => Shown::of(&html::text_blocks(text.unwrap_or_default()), text.map_or(0, str::len)),
        }
    }

    /// Take in the words of `blocks`. How many blocks there are, those inside tables too.
    fn read(&mut self, blocks: &[html::Block]) -> usize {
        let mut count = blocks.len();
        for block in blocks {
            self.words.extend(block.spans.iter().flat_map(|s| s.text.chars()).filter(|c| !c.is_whitespace()));
            // (Tables stand at most [`html::MAX_TABLE_DEPTH`] deep.)
            if let html::BlockKind::Table(table) = &block.kind {
                for cell in table.rows.iter().flat_map(|r| &r.cells) {
                    count = count.saturating_add(self.read(&cell.blocks));
                }
            }
        }
        count
    }
}

/// `text` after `all`, a blank line between them.
fn append(mut all: String, text: &str) -> String {
    if text.trim().is_empty() {
        return all;
    }
    if !all.is_empty() {
        all.push_str(if all.ends_with('\n') { "\n" } else { "\n\n" });
    }
    all.push_str(text);
    all
}

/// Whether the place `at` in `text` is inside a word.
fn in_word(text: &str, at: usize) -> bool {
    let of_word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.split_at_checked(at).is_some_and(|(before, after)| of_word(before.chars().next_back()) && of_word(after.chars().next()))
}

fn has_style_sheet(html: &str) -> bool {
    html.as_bytes().windows(6).any(|tag| tag.eq_ignore_ascii_case(b"<style"))
}

/// Whether `html`, of which a wide light pane shows `shown`, may show another pane more: it has an
/// `@media`, and hides words or a picture, or has one behind a box.
fn looks_otherwise(html: &str, shown: &Shown) -> bool {
    let lower = html.to_ascii_lowercase();
    let more = !shown.hidden.trim().is_empty() || lower.matches("<img").count() > shown.pictures.len() || lower.contains("url(");
    more && !html::media_lists(html).is_empty()
}

/// What it costs to read what `html` shows and hides, in bytes laid out: it is laid out once for what
/// it shows and once for each look its `@media` may give it ([`html::text_and_hidden`]), and one
/// with a style sheet costs as much as 8 KB do, however short it is. (No more than the pane reads
/// counts: what is past that is pictures written into it, which cost next to nothing.)
fn work(html: &str) -> usize {
    let length = html.len().min(html::MAX_INPUT);
    if !has_style_sheet(html) {
        return length.saturating_mul(2);
    }
    let looks = if html::media_lists(html).is_empty() { 1 } else { html::MAX_MEDIA_ENVS };
    length.max(8 * 1024).saturating_mul(looks.saturating_add(1))
}

/// Whether the HTML `text` shows nothing: no words, hidden ones among them, and no picture. (Not
/// when it is longer than is read: what comes after isn't known.)
fn shows_nothing(text: &str) -> bool {
    if text.len() > html::MAX_INPUT {
        return false;
    }
    let (words, hidden) = html::text_and_hidden(text);
    if !words.trim().is_empty() || !hidden.trim().is_empty() {
        return false;
    }
    let blocks = html::parse_text(text);
    // (A line across the pane, and a box with a background or a border, are shown without any words.)
    if blocks.iter().any(|b| matches!(b.kind, html::BlockKind::Rule | html::BlockKind::Table(_))) {
        return false;
    }
    // (A picture behind a box too, also one written into the message, which `parse_text` leaves out,
    // and one that only a narrow pane or a dark one shows.)
    let lower = text.to_ascii_lowercase();
    html::images(&blocks).is_empty()
        && !lower.contains("<img")
        && !lower.split("background").skip(1).any(|rest| rest.trim_start().starts_with('='))
        && !lower.contains("url(")
}

/// Whether what follows `html` starts on a line of its own.
fn ends_a_block(html: &str) -> bool {
    let bytes = html.trim_end().as_bytes();
    ["</html>", "</body>", "</div>", "</p>", "</table>"]
        .iter()
        .any(|end| bytes.len().checked_sub(end.len()).and_then(|at| bytes.get(at..)).is_some_and(|tail| tail.eq_ignore_ascii_case(end.as_bytes())))
}
