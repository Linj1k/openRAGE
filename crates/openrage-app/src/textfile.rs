//! Binary game files with a text form that turns back into the file: the text tables of all
//! games ([`crate::texttable`]), GTA IV's placements, animations, effects, path nodes and
//! navigation meshes, and GTA V's path nodes and navigation meshes ([`crate::gta4::TextForm`]). Exported and imported the same way.

use std::path::Path;

use anyhow::Result;
use rage_core::game::Game;

use crate::gta4::TextForm;
use crate::texttable::{self, Kind};

/// How a file is turned into text and back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFile {
    Table(Kind),
    Form(TextForm),
}

impl TextFile {
    /// The kind of the file called `name`. Those of one game only ([`TextForm`]) count only if `forms`
    /// (other games use some of the same extensions for something else).
    pub fn of(name: &str, forms: bool) -> Option<Self> {
        let form = || TextForm::of(name).filter(|_| forms).map(Self::Form);
        Kind::of(name).map(Self::Table).or_else(form)
    }

    /// The kind of the file called `name` in `game`: only of files that game has. Red Dead Redemption 2's text
    /// tables are read as the files they are outside an archive.
    pub fn in_game(game: Game, name: &str) -> Option<Self> {
        if game == Game::Rdr2 {
            return texttable::is_rdr2_text_table(name).then_some(Self::Table(Kind::Yldb));
        }
        let found = match game {
            Game::Gta4 => Self::of(name, true).filter(|f| !matches!(f, Self::Form(form) if form.is_gta5())),
            Game::Gta5(_) => Self::of(name, true).filter(|f| !matches!(f, Self::Form(form) if !form.is_gta5())),
            Game::Rdr2 | Game::Gta6 => None,
        };
        found.filter(|f| match f {
            Self::Table(kind) => (*kind == Kind::Gxt) == (game == Game::Gta4),
            Self::Form(_) => true,
        })
    }

    /// What such a file is called, for messages and file dialogs.
    pub fn name(self) -> &'static str {
        match self {
            Self::Table(kind) => kind.name(),
            Self::Form(form) => form.name(),
        }
    }

    /// The extension of the text file.
    pub fn text_extension(self) -> &'static str {
        match self {
            Self::Table(kind) => kind.text_extension(),
            Self::Form(form) if form.is_gta5() => "xml",
            Self::Form(_) => "txt",
        }
    }

    /// What the text of the file called `name` is saved as (`american.oxt`, `amb@smoking.wad.txt`):
    /// GTA IV has files of one name and several kinds, so those keep their extension.
    pub fn text_file_name(self, name: &str) -> String {
        let stem = match self {
            Self::Table(_) => name.rsplit_once('.').map_or(name, |(stem, _)| stem),
            Self::Form(_) => name,
        };
        format!("{stem}.{}", self.text_extension())
    }

    /// The file as text. `game` is for names of models.
    pub fn to_text(self, game: Option<&Path>, data: &[u8]) -> Result<String> {
        Ok(match self {
            Self::Table(kind) => texttable::to_text(kind, data)?.0,
            Self::Form(form) => form.to_text(game, data)?.0,
        })
    }

    /// The file an edited text stands for; `None` if the text changes nothing. What the text
    /// does not say is taken from `original`.
    pub fn from_text(self, text: &str, original: &[u8]) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Table(kind) => {
                let data = texttable::from_text(kind, text)?;
                // The original may be laid out differently: what counts is what it says.
                let same = texttable::to_text(kind, original)?.0 == texttable::to_text(kind, &data)?.0;
                Ok((!same).then_some(data))
            }
            Self::Form(form) => form.from_text(text, original),
        }
    }
}

/// The text of a file that GTA IV's image archives (`.img`) hold in whole sectors: without the zeros it is filled
/// up with, and of a cutscene (`.cut`) without the leftovers of memory behind its last section. `data` as it is
/// if it is no such text.
pub fn without_filling<'a>(name: &str, data: &'a [u8]) -> &'a [u8] {
    const SECTOR: usize = 2048;
    const LAST: &[u8] = b"[SECTION_END]";
    if data.is_empty() || !data.len().is_multiple_of(SECTOR) {
        return data;
    }
    let mut end = data.iter().rposition(|b| *b != 0).map_or(0, |last| last + 1);
    if crate::formats::extension(name) == "cut"
        && let Some(section) = data.windows(LAST.len()).rposition(|w| w == LAST)
    {
        let rest = &data[section + LAST.len()..end];
        end = section + LAST.len() + rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
    }
    let text = std::str::from_utf8(&data[..end]).is_ok_and(|t| !t.is_empty() && !t.contains('\0'));
    if text { &data[..end] } else { data }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_fills_a_sector_is_no_part_of_the_text() {
        let sector = |text: &[u8]| {
            let mut data = text.to_vec();
            data.resize(2048, 0);
            data
        };
        assert_eq!(without_filling("a.ide", &sector(b"objs\r\nend\r\n")), b"objs\r\nend\r\n");
        let cut = sector(b"[SECTION_START]\r\n[SECTION_END]\r\n\xCD\xCD\xDE\x24\r\n");
        assert_eq!(without_filling("b_5.CUT", &cut), b"[SECTION_START]\r\n[SECTION_END]\r\n");
        // Not text, not whole sectors, or UTF-16, whose last byte may be zero: as it is.
        for data in [sector(b"a\0b"), sector(b"\xCD\xCD"), sector(b""), b"abc\0\0".to_vec()] {
            assert_eq!(without_filling("a.dat", &data), data);
        }
    }

    #[test]
    fn kinds_of_one_game_are_only_known_there() {
        assert_eq!(TextFile::of("a.WAD", true), Some(TextFile::Form(TextForm::Animations)));
        assert_eq!(TextFile::of("a.wad", false), None);
        assert_eq!(TextFile::of("a.gxt2", false), Some(TextFile::Table(Kind::Gxt2)));
        assert_eq!(TextFile::of("a.txt", true), None);
    }

    #[test]
    fn the_text_file_is_named_after_the_file() {
        let name = |n: &str| TextFile::of(n, true).unwrap().text_file_name(n);
        assert_eq!(name("american.gxt2"), "american.oxt");
        assert_eq!(name("walk.wad"), "walk.wad.txt");
        assert_eq!(name("core.wpfl"), "core.wpfl.txt");
        assert_eq!(name("nodes1.ynd"), "nodes1.ynd.xml");
    }

    #[test]
    fn a_text_that_changes_nothing_gives_no_file() {
        let table = TextFile::Table(Kind::NameTable);
        // Without the last zero byte: laid out differently, but the same names.
        assert_eq!(table.from_text("a\nb\n", b"a\0b").unwrap(), None);
        assert_eq!(table.from_text("a\nc\n", b"a\0b\0").unwrap().unwrap(), b"a\0c\0");
        assert!(TextFile::Form(TextForm::Animations).from_text("", b"no resource").is_err());
    }
}
