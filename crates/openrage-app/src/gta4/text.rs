//! Files with a text form that turns back into the file. GTA IV: placement files (`.wpl`), animation
//! dictionaries (`.wad`), effect lists (`.wpfl`), path nodes (`.nod`) and navigation meshes (`.wnv`). GTA V:
//! path nodes (`.ynd`), as XML. GTA V and Red Dead Redemption 2: navigation meshes (`.ynv`) and the resources of
//! [`rage_formats::forms`], as XML too.

use std::path::Path;

use anyhow::{Context, Result, bail};
use rage_formats::forms::{Kind, root_element};
use rage_formats::{nod, wad_write, wnv, wpfl, ynd, ynv};
use rage_resource::Resource;

/// Kinds of files with a text form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextForm {
    Placements,
    Animations,
    Effects,
    Paths,
    NavMesh,
    /// GTA V's path nodes.
    PathsV,
    /// Navigation meshes of GTA V and Red Dead Redemption 2.
    NavMeshV,
    /// A resource of GTA V or Red Dead Redemption 2.
    Resource(Kind),
}

impl TextForm {
    /// The kind of the file called `name`, if it has a text form.
    pub fn of(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        match lower.rsplit_once('.')?.1 {
            "wpl" => Some(Self::Placements),
            "wpfl" => Some(Self::Effects),
            "nod" => Some(Self::Paths),
            "ynd" => Some(Self::PathsV),
            "ynv" => Some(Self::NavMeshV),
            "wnv" => Some(Self::NavMesh),
            "wad" => Some(Self::Animations),
            _ => Kind::of(name).map(Self::Resource),
        }
    }

    /// The kind an XML is of, by its root element.
    pub fn of_xml(xml: &str) -> Option<Self> {
        match root_element(xml)? {
            "PathNodes" => Some(Self::PathsV),
            "NavMesh" => Some(Self::NavMeshV),
            _ => Kind::of_xml(xml).map(Self::Resource),
        }
    }

    /// Whether the window shows and edits the text. Those of the others are
    /// several megabytes long.
    pub fn in_window(self) -> bool {
        matches!(self, Self::Placements | Self::Paths | Self::NavMesh | Self::PathsV | Self::Resource(_))
    }

    /// Whether these are files of GTA V, which are resources and open as models too.
    pub fn is_gta5(self) -> bool {
        matches!(self, Self::PathsV | Self::NavMeshV | Self::Resource(_)) && self != Self::Resource(Kind::PoseMatchers)
    }

    /// Whether these are files of Red Dead Redemption 2.
    pub fn is_rdr2(self) -> bool {
        matches!(self, Self::NavMeshV | Self::Resource(_))
            && !matches!(self, Self::Resource(Kind::PoseMatcher | Kind::MoveNetwork))
    }

    /// Whether the text is XML, as for all but GTA IV's files.
    pub fn is_xml(self) -> bool {
        self.is_gta5() || self.is_rdr2()
    }

    /// The text of a file whose text [is XML](Self::is_xml).
    pub fn to_xml(self, data: &[u8]) -> Result<crate::metadata::Xml> {
        let (text, _) = self.to_text(None, data)?;
        Ok(crate::metadata::Xml { text, encoding: crate::metadata::Encoding::Meta, root: None, errors: Vec::new() })
    }

    /// The name of the format.
    pub fn name(self) -> &'static str {
        match self {
            Self::Placements => "GTA IV placement file",
            Self::Animations => "GTA IV animations",
            Self::Effects => "GTA IV effect list",
            Self::Paths => "GTA IV path nodes",
            Self::NavMesh => "GTA IV navigation mesh",
            Self::PathsV => "GTA V path nodes",
            Self::NavMeshV => "navigation mesh",
            Self::Resource(kind) => kind.name(),
        }
    }

    /// What the number of [`TextForm::to_text`] counts.
    pub fn counts(self) -> &'static str {
        match self {
            Self::Placements => "records",
            Self::Animations => "animations",
            Self::Effects => "effects and rules",
            Self::Paths | Self::PathsV => "nodes",
            Self::NavMesh | Self::NavMeshV => "polygons",
            Self::Resource(kind) => kind.counts(),
        }
    }

    /// The file as text, and how much it holds. `game` is for names of models.
    pub fn to_text(self, game: Option<&Path>, data: &[u8]) -> Result<(String, usize)> {
        match self {
            Self::Placements => super::wpl_to_text(game, data),
            Self::Animations => {
                let dictionary = wad_write::read(&Resource::from_rsc5(data)?)?;
                Ok((dictionary.to_text()?, dictionary.names().len()))
            }
            Self::Effects => Ok(wpfl::text::to_text(&Resource::from_rsc5(data)?)?),
            Self::Paths => {
                let nodes = nod::parse(data)?;
                Ok((nodes.to_text(), nodes.vehicles.len() + nodes.peds.len()))
            }
            Self::NavMesh => {
                let mesh = wnv::parse(&Resource::from_rsc5(data)?)?;
                Ok((mesh.to_text(), mesh.polygons.len()))
            }
            Self::Resource(kind) => Ok(kind.to_xml(&crate::forms::resource_of(kind, data)?)?),
            Self::PathsV | Self::NavMeshV => self.resource_to_xml(&crate::forms::resource(data)?),
        }
    }

    /// A resource whose text [is XML](Self::is_xml), and how much it holds.
    pub fn resource_to_xml(self, res: &Resource) -> Result<(String, usize)> {
        match self {
            Self::PathsV => {
                let nodes = ynd::read(res)?;
                Ok((nodes.to_xml(), nodes.len()))
            }
            Self::NavMeshV => Ok(ynv::to_xml(res)?),
            Self::Resource(kind) => Ok(kind.to_xml(res)?),
            _ => bail!("the text of a {} is no XML", self.name()),
        }
    }

    /// The file an edited text stands for; `None` if the text changes
    /// nothing. What the text does not say is taken from `original`.
    pub fn from_text(self, text: &str, original: &[u8]) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Placements => {
                let data = super::wpl_from_text(text, Some(original))?;
                Ok((data != original).then_some(data))
            }
            Self::Animations => {
                let (_, flags) = rage_resource::rsc5_header(original).context("no RSC5 header")?;
                let mut dictionary = wad_write::read(&Resource::from_rsc5(original)?)?;
                let changes = dictionary.apply_text(text)?;
                if !changes.any() {
                    return Ok(None);
                }
                let file = dictionary.write(flags)?;
                // What was written must say what the text says.
                let back = wad_write::read(&Resource::from_rsc5(&file)?)?;
                anyhow::ensure!(back.same_as(&dictionary), "the written animations do not read back the same");
                Ok(Some(file))
            }
            Self::Effects => {
                let (_, flags) = rage_resource::rsc5_header(original).context("no RSC5 header")?;
                Ok(wpfl::text::from_text(&Resource::from_rsc5(original)?, flags, text)?)
            }
            Self::Paths => {
                let data = nod::from_text(text, &nod::parse(original)?)?.write()?;
                Ok((data != original).then_some(data))
            }
            Self::NavMesh => {
                let (_, flags) = rage_resource::rsc5_header(original).context("no RSC5 header")?;
                Ok(wnv::from_text(&Resource::from_rsc5(original)?, flags, text)?)
            }
            Self::PathsV => Ok(ynd::from_xml(&Resource::from_rsc7(original)?, text)?),
            Self::NavMeshV => crate::forms::nav_mesh_from_xml(original, text),
            Self::Resource(kind) => crate::forms::from_xml(kind, original, text),
        }
    }
}
