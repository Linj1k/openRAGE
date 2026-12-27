//! A clip dictionary as the XML [`parse_xml`](super::parse_xml) reads: the
//! names, the timing of the clips and every animation's frames.

use std::fmt::Write;

use rage_resource::{Resource, ResourceError};

use super::super::clip::{
    RDR2_CLIP_PART, RDR2_CLIP_SINGLE, bad, map_objects, parse_ycd_rdr2, read_animation_rdr2, single_float_tracks,
};
use super::{
    Edit, LAYER, NewAnimation, SYS, Target, difference, frames_of, parse_xml, short_name, targets, write_rdr2,
};

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The name a pointer leads to, without `pack:/` and its extension.
fn name_at(res: &Resource, pointer: u64) -> String {
    let name = if pointer == 0 { String::new() } else { res.string(pointer).unwrap_or_default() };
    short_name(&name).to_owned()
}

fn float(res: &Resource, at: u64) -> Result<f32, ResourceError> {
    Ok(f32::from_bits(res.u32(at)?))
}

/// The name of the animation a layer plays, if it has one.
fn animation_name_xml(out: &mut String, res: &Resource, animation: u64) -> Result<(), ResourceError> {
    let name = if animation == 0 { String::new() } else { name_at(res, res.u64(animation + 0x30)?) };
    if !name.is_empty() {
        let _ = writeln!(out, "<Animation>pack:/{}.anim</Animation>", escape(&name));
    }
    Ok(())
}

fn layer_xml(out: &mut String, res: &Resource, at: u64) -> Result<(), ResourceError> {
    animation_name_xml(out, res, res.u64(at)?)?;
    for (tag, offset) in [("StartTime", 0x28), ("EndTime", 0x2C), ("Speed", 0x30)] {
        let _ = writeln!(out, "<{tag} value=\"{}\" />", float(res, at + offset)?);
    }
    if res.bytes(at + 0x10, 12)?.iter().any(|&b| b != 0) {
        out.push_str("<Unknown_10 />\n");
    }
    Ok(())
}

fn part_xml(out: &mut String, res: &Resource, at: u64) -> Result<(), ResourceError> {
    let _ = writeln!(out, "<Item>\n<Duration value=\"{}\" />\n<Clips>", float(res, at + 0x10)?);
    let (layers, count) = (res.u64(at)?, res.u16(at + 8)?);
    for j in 0..u64::from(count) {
        out.push_str("<Item>\n");
        layer_xml(out, res, layers + j * LAYER)?;
        out.push_str("</Item>\n");
    }
    out.push_str("</Clips>\n</Item>\n");
    Ok(())
}

fn parts_xml(out: &mut String, res: &Resource, clip: u64) -> Result<(), ResourceError> {
    let (list, count) = (res.u64(clip + 0x68)?, res.u16(clip + 0x70)?);
    out.push_str("<Parts>\n");
    for i in 0..u64::from(count) {
        part_xml(out, res, list + i * RDR2_CLIP_PART)?;
    }
    out.push_str("</Parts>\n");
    Ok(())
}

fn clip_xml(out: &mut String, res: &Resource, clip: u64) -> Result<(), ResourceError> {
    let name = name_at(res, res.u64(clip + 0x28)?);
    let _ = writeln!(out, "<Item>\n<Name>pack:/{}.clip</Name>", escape(&name));
    if res.u32(clip + 0x20)? == RDR2_CLIP_SINGLE {
        layer_xml(out, res, clip + 0x68)?;
    } else {
        parts_xml(out, res, clip)?;
    }
    out.push_str("</Item>\n");
    Ok(())
}

/// One channel holding the same value on every frame.
fn static_channel(out: &mut String, format: u8, v: [f32; 4]) {
    let _ = match format {
        0 => {
            writeln!(out, "<Item type=\"StaticVector3\"><Value x=\"{}\" y=\"{}\" z=\"{}\" /></Item>", v[0], v[1], v[2])
        }
        1 => writeln!(
            out,
            "<Item type=\"StaticQuaternion\"><Value x=\"{}\" y=\"{}\" z=\"{}\" w=\"{}\" /></Item>",
            v[0], v[1], v[2], v[3]
        ),
        _ => writeln!(out, "<Item type=\"StaticFloat\"><Value value=\"{}\" /></Item>", v[0]),
    };
}

/// One float of a track over the frames.
fn float_channel(out: &mut String, values: &[[f32; 4]], component: usize) {
    let first = values[0][component];
    if values.iter().all(|v| v[component] == first) {
        let _ = writeln!(out, "<Item type=\"StaticFloat\"><Value value=\"{first}\" /></Item>");
        return;
    }
    out.push_str("<Item type=\"QuantizeFloat\"><Values>");
    for (i, v) in values.iter().enumerate() {
        let _ = write!(out, "{}{}", if i % 10 == 0 { "\n" } else { " " }, v[component]);
    }
    out.push_str("\n</Values></Item>\n");
}

fn track_xml(out: &mut String, format: u8, values: &[[f32; 4]], single: bool) -> Result<(), ResourceError> {
    let components = match format {
        0 => 3,
        1 => 4,
        2 => 1,
        3 => 2,
        _ => return Err(bad(format!("a track of an unknown format ({format})"))),
    };
    out.push_str("<Item>\n<Channels>\n");
    let constant = values.iter().all(|v| v[..components] == values[0][..components]);
    // A track can be one static float in every block and still differ from
    // block to block: then it needs its frames.
    if single && constant {
        static_channel(out, 2, values[0]);
    } else if constant && format != 3 {
        static_channel(out, format, values[0]);
    } else {
        (0..components).for_each(|c| float_channel(out, values, c));
    }
    out.push_str("</Channels>\n</Item>\n");
    Ok(())
}

fn animation_xml(out: &mut String, animation: &NewAnimation) -> Result<(), ResourceError> {
    let frames = animation.values.first().map_or(0, Vec::len);
    let _ = writeln!(out, "<Item>\n<Name>pack:/{}.anim</Name>", escape(&animation.name));
    let _ = writeln!(out, "<FrameCount value=\"{frames}\" />");
    let _ = writeln!(out, "<SequenceSize value=\"{}\" />", frames.div_ceil(16) * 16 - 1);
    let _ = writeln!(out, "<Duration value=\"{}\" />\n<BoneIds>", animation.duration);
    for t in &animation.tracks {
        let _ = writeln!(
            out,
            "<Item><BoneId value=\"{}\" /><TrackId value=\"{}\" /><TypeId value=\"{}\" /></Item>",
            t.bone, t.track, t.format
        );
    }
    let _ = writeln!(out, "</BoneIds>\n<Sequences>\n<Item>\n<FrameCount value=\"{frames}\" />\n<Tracks>");
    for (k, (track, values)) in animation.tracks.iter().zip(&animation.values).enumerate() {
        track_xml(out, track.format, values, animation.single.contains(&k))?;
    }
    out.push_str("</Tracks>\n</Item>\n</Sequences>\n</Item>\n");
    Ok(())
}

/// The frames of an animation, with the tracks stored as one static float.
fn with_single(res: &Resource, target: &Target) -> Result<NewAnimation, ResourceError> {
    let mut animation = frames_of(res, target)?;
    let single = single_float_tracks(res, target.at, animation.tracks.len())?;
    animation.single = single;
    Ok(animation)
}

impl Edit {
    /// The edit without a new name for the dictionary.
    fn keeping_name(self) -> Edit {
        Edit { name: None, ..self }
    }
}

/// Whether there is something to write of an animation.
fn has_frames(animation: &NewAnimation) -> bool {
    !animation.tracks.is_empty() && animation.values.iter().all(|v| !v.is_empty())
}

/// The animations that have frames.
fn animations(res: &Resource) -> Result<Vec<NewAnimation>, ResourceError> {
    let all: Vec<NewAnimation> = targets(res)?.iter().map(|t| with_single(res, t)).collect::<Result<_, _>>()?;
    Ok(all.into_iter().filter(has_frames).collect())
}

/// A clip dictionary (`.ycd`) named `name` as XML. Animations without tracks
/// or frames are left out, as are the clips' tags and properties:
/// [`write_rdr2`](super::write_rdr2) keeps the template's.
pub fn to_xml(res: &Resource, name: &str) -> Result<String, ResourceError> {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<RDR2ClipDictionary version=\"0\">\n");
    let _ = writeln!(out, "<Name>{}</Name>\n<Clips>", escape(name));
    for clip in map_objects(res, res.u64(SYS + 0x48)?, res.u16(SYS + 0x50)?.into())? {
        clip_xml(&mut out, res, clip)?;
    }
    out.push_str("</Clips>\n<AnimDict>\n<Animations>\n");
    for animation in animations(res)? {
        animation_xml(&mut out, &animation)?;
    }
    out.push_str("</Animations>\n</AnimDict>\n</RDR2ClipDictionary>\n");
    Ok(out)
}

/// The clips and their timing, to compare them.
fn clips_of(res: &Resource) -> Result<String, ResourceError> {
    parse_ycd_rdr2(res).map(|d| format!("{:?}", d.clips))
}

/// Checks that the frames of `before`'s animation are those of `after`'s.
fn check_frames(before: &Resource, target: &Target, after: &Resource, written: &[Target]) -> Result<(), ResourceError> {
    let old = frames_of(before, target)?;
    if !has_frames(&old) {
        return Ok(());
    }
    let new = written.iter().find(|t| t.hash == target.hash).ok_or_else(|| bad("an animation is gone"))?;
    difference(&old, &read_animation_rdr2(after, new.at)?).map_or(Ok(()), |d| Err(bad(format!("through XML: {d}"))))
}

/// Writes the dictionary as XML and that XML back into it, and checks that
/// the clips, their timing and the frames are the same.
pub(super) fn check_round_trip(res: &Resource) -> Result<(), ResourceError> {
    let written = write_rdr2(res, &parse_xml(&to_xml(res, "check")?)?.keeping_name())?;
    if clips_of(res)? != clips_of(&written)? {
        return Err(bad("the clips changed on the way through XML"));
    }
    let after = targets(&written)?;
    targets(res)?.iter().try_for_each(|t| check_frames(res, t, &written, &after))
}

#[cfg(test)]
mod tests {
    use super::track_xml;

    #[test]
    fn a_single_float_that_differs_between_blocks_keeps_its_frames() {
        let xml = |values: &[[f32; 4]]| {
            let mut out = String::new();
            track_xml(&mut out, 2, values, true).unwrap();
            out
        };
        assert!(xml(&[[0.5, 0.0, 0.0, 1.0]; 2]).contains("StaticFloat"));
        assert!(xml(&[[0.5, 0.0, 0.0, 1.0], [0.25, 0.0, 0.0, 1.0]]).contains("QuantizeFloat"));
    }
}
