//! Files exported to another format, put back in place of the file they came from.
//!
//! "Replace" with the text, XML or Flash file an entry was exported to writes the entry in its own format, not
//! the exported file as it is, which the game could not read. An export that goes back in another way (a model, a
//! picture, a sound) is refused, with the way it does.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use rage_core::game::Game;
use rage_crypto::GtaVKeys;
use rage_rpf::vfs::Node;

use crate::formats::{self, Format};
use crate::textfile::TextFile;

/// What an exported file is turned back into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Back {
    /// A Scaleform movie, from a Flash file.
    Movie,
    /// A text table, or another file with a text form, from its text.
    Text(TextFile),
    /// Metadata, from its XML.
    Metadata,
    /// A clip dictionary, from its XML.
    Clips,
}

fn has_extension(name: &str, ext: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext))
}

/// What the file `name` can be for the entry `vpath` of `game`, by their names.
fn back_of(game: Game, vpath: &str, name: &str) -> Option<Back> {
    if has_extension(vpath, "gfx") && has_extension(name, "swf") {
        return Some(Back::Movie);
    }
    if let Some(form) = TextFile::in_game(game, vpath) {
        return has_extension(name, form.text_extension()).then_some(Back::Text(form));
    }
    if !has_extension(name, "xml") {
        None
    } else if has_extension(vpath, "ycd") {
        Some(Back::Clips)
    } else {
        // (GTA IV has none; its cutscenes have an extension of GTA V's metadata.)
        (game != Game::Gta4 && crate::metadata::is_metadata(vpath)).then_some(Back::Metadata)
    }
}

/// Whether [`content`] turns an export of this format back into the file called `vpath`.
pub fn takes(game: Game, vpath: &str, format: Format) -> bool {
    let extension = match format {
        Format::Xml => "xml",
        Format::Swf => "swf",
        Format::Text => match TextFile::in_game(game, vpath) {
            Some(form) if form.text_extension() != "xml" => form.text_extension(),
            _ => return false,
        },
        _ => return false,
    };
    back_of(game, vpath, &format!("export.{extension}")).is_some()
}

/// The format a file called `name` is an export in, if such a file cannot be the entry itself.
fn export_format(name: &str) -> Option<Format> {
    Some(match formats::extension(name).as_str() {
        "obj" => Format::Obj,
        "glb" | "gltf" => Format::Gltf,
        "xml" => Format::Xml,
        "odr" | "oft" | "odd" | "otd" | "oac" => Format::OpenFormats,
        "wav" => Format::Wav,
        "dds" => Format::Dds,
        "png" | "jpg" | "jpeg" | "tga" | "bmp" | "webp" => Format::Png,
        _ => return None,
    })
}

/// Refuses an export that goes into the entry `vpath`, but not through here: written as it is, the game could not
/// read it.
fn refuse_other_ways(game: Game, vpath: &str, name: &str) -> Result<()> {
    let Some(format) = export_format(name).filter(|f| formats::imports(game, vpath).contains(f)) else {
        return Ok(());
    };
    let way = match format {
        Format::Obj | Format::Gltf | Format::Xml => "use \"Import …\" in its context menu or `openrage replace-model`",
        Format::OpenFormats => "use \"Import openFormats…\" in its context menu or `openrage import-openformats`",
        Format::Wav => "open it and replace its sounds, or use `openrage audio --replace`",
        _ => "open it and replace its textures, or use `openrage textures --set`",
    };
    let entry = vpath.rsplit('/').next().unwrap_or(vpath);
    bail!("{name} cannot take the place of {entry} as it is: {way}")
}

/// The bytes of a file as it is outside an archive (mods included); `None` if there is no such file.
fn read(game_dir: &Path, game: Game, keys: Option<Arc<GtaVKeys>>, vpath: &str) -> Result<Option<Vec<u8>>> {
    let Ok((node, _)) = rage_mods::resolve(game_dir, vpath, keys) else { return Ok(None) };
    Ok(Some(match node {
        _ if game == Game::Rdr2 => crate::rdr2::metadata::file(game_dir, vpath)?,
        Node::ArchiveFile(rpf, id) => rpf.read(id)?,
        Node::Gta4File(a, id) => a.read(id)?,
        Node::PlainFile(p) => std::fs::read(p)?,
        _ => bail!("{vpath} is not a file that can be converted"),
    }))
}

/// What `file` puts at `target`: the path (only GTA VI's may differ, see [`crate::gta6::convert::read`]) and the
/// bytes, turned back into the format of the entry there if the file is an export of it.
pub fn read_file(game_dir: &Path, keys: Option<Arc<GtaVKeys>>, target: &str, file: &Path) -> Result<(String, Vec<u8>)> {
    let (target, data) = crate::gta6::convert::read(game_dir, target, file)?;
    if crate::gta6::install::is_gta6(game_dir) {
        return Ok((target, data));
    }
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let data = content(game_dir, keys, &target, &name, data)?;
    Ok((target, data))
}

/// What replacing the entry `vpath` with the file `name` holding `data` writes: `data` turned back into the
/// entry's format if the file is an export of it, else `data` as it is.
pub fn content(
    game_dir: &Path,
    keys: Option<Arc<GtaVKeys>>,
    vpath: &str,
    name: &str,
    data: Vec<u8>,
) -> Result<Vec<u8>> {
    let game = crate::batch::game_of(game_dir);
    let Some(back) = back_of(game, vpath, name) else {
        refuse_other_ways(game, vpath, name)?;
        return Ok(data);
    };
    let Some(original) = read(game_dir, game, keys, vpath)? else {
        // Metadata may be XML text in a new file.
        if back == Back::Metadata {
            return Ok(data);
        }
        bail!("there is no {vpath} yet, which {name} would be converted for");
    };
    convert(game, back, &original, data).with_context(|| format!("{name} does not fit {vpath}"))
}

fn convert(game: Game, back: Back, original: &[u8], data: Vec<u8>) -> Result<Vec<u8>> {
    let text = |data: Vec<u8>| String::from_utf8(data).context("the file is not UTF-8 text");
    Ok(match back {
        Back::Movie => rage_formats::media::swf_to_gfx(&data, original)?,
        Back::Text(form) => {
            let text = text(data)?;
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            form.from_text(text, original)?.unwrap_or_else(|| original.to_vec())
        }
        Back::Metadata | Back::Clips if game == Game::Rdr2 => rdr2_metadata(original, data)?,
        Back::Metadata | Back::Clips => crate::metadata::with_xml(original, &text(data)?)?,
    })
}

/// Red Dead Redemption 2's metadata and clip dictionaries; a file that is text itself is written as it is.
fn rdr2_metadata(original: &[u8], data: Vec<u8>) -> Result<Vec<u8>> {
    if rage_rpf::rpf8::parse_resource_file(original).is_none() && !rage_formats::pso::is_pso(original) {
        return Ok(data);
    }
    let text = String::from_utf8(data).context("the file is not UTF-8 text")?;
    crate::rdr2::metadata::from_xml(original, &text)
}

#[cfg(test)]
mod tests {
    use rage_core::game::Gta5Edition;

    use super::*;
    use crate::gta4::TextForm;
    use crate::texttable::Kind;

    const GTA5: Game = Game::Gta5(Gta5Edition::Legacy);

    #[test]
    fn exports_are_recognised_by_both_names() {
        let table = |kind| Some(Back::Text(TextFile::Table(kind)));
        let form = |form| Some(Back::Text(TextFile::Form(form)));
        assert_eq!(back_of(GTA5, "a.rpf/hud.GFX", "hud.swf"), Some(Back::Movie));
        assert_eq!(back_of(GTA5, "a.rpf/nodes1.ynd", "nodes1.ynd.XML"), form(TextForm::PathsV));
        assert_eq!(back_of(GTA5, "a.rpf/x.ymt", "x.ymt.xml"), Some(Back::Metadata));
        assert_eq!(back_of(GTA5, "a.rpf/x.ycd", "x.ycd.xml"), Some(Back::Clips));
        assert_eq!(back_of(GTA5, "a.rpf/x.gxt2", "x.oxt"), table(Kind::Gxt2));
        assert_eq!(back_of(Game::Rdr2, "a.rpf/x.yldb", "x.oxt"), table(Kind::Yldb));
        assert_eq!(back_of(Game::Gta4, "a.img/x.nod", "x.nod.txt"), form(TextForm::Paths));
        for (game, vpath, name) in [
            (GTA5, "a.gfx", "b.gfx"),
            (GTA5, "a.ynd", "a.ynd"),
            (GTA5, "a.dat", "a.xml"),
            (GTA5, "a.nod", "a.nod.txt"),
            (Game::Gta4, "a.nod", "a.xml"),
            (Game::Gta4, "a.cut", "a.xml"),
            (Game::Rdr2, "a.ynv", "a.ynv.xml"),
        ] {
            assert_eq!(back_of(game, vpath, name), None, "{vpath} {name}");
        }
    }

    #[test]
    fn exports_that_go_back_in_another_way_are_refused() {
        let content = |vpath: &str, name: &str| content(Path::new("/nowhere"), None, vpath, name, vec![1]);
        for (vpath, name) in [("a.rpf/b.ydr", "b.obj"), ("a.rpf/b.ytd", "b.png"), ("a.rpf/b.awc", "b.wav")] {
            let error = content(vpath, name).unwrap_err().to_string();
            assert!(error.contains("openrage "), "{name}: {error}");
        }
        assert_eq!(content("a.rpf/b.dat", "b.obj").unwrap(), [1], "a file no model goes into");
        assert!(content("a.rpf/b.gfx", "b.swf").is_err(), "nothing to convert it for");
    }

    #[test]
    fn other_files_are_written_as_they_are() {
        let content = content(Path::new("/nowhere"), None, "a.rpf/b.ydr", "c.ydr", vec![1, 2]);
        assert_eq!(content.unwrap(), [1, 2]);
    }

    #[test]
    fn a_flash_file_becomes_a_movie_again() {
        // An empty stage, no frames, and the tag that ends the movie.
        let movie = |signature: &[u8; 3]| [&signature[..], &[8, 15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]].concat();
        assert_eq!(convert(GTA5, Back::Movie, &movie(b"GFX"), movie(b"FWS")).unwrap(), movie(b"GFX"));
        assert!(convert(GTA5, Back::Movie, &movie(b"GFX"), b"nothing".to_vec()).is_err());
    }

    #[test]
    fn a_file_is_only_written_with_xml_that_fits_it() {
        assert_eq!(convert(GTA5, Back::Metadata, b"<a/>", b"<b/>".to_vec()).unwrap(), b"<b/>");
        assert!(convert(GTA5, Back::Clips, b"RSC7", b"<b/>".to_vec()).is_err(), "a damaged file is no template");
        assert!(convert(GTA5, Back::Metadata, b"RBF0", b"<b/>".to_vec()).is_err());
    }
}
