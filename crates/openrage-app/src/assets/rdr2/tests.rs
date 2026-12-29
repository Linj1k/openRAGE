use super::super::game::Source;
use super::*;

#[test]
fn what_is_below_a_pack_is_told_apart_from_the_base_game() {
    let pack = "x64/dlcpacks/zzpack/dlc.rpf/x64/levels/rdr3/props/generic/zz.rpf/zz.ydr";
    assert_eq!(Rdr2.dlc(pack), Some("zzpack"));
    assert_eq!(Rdr2.dlc("packs_0.rpf/packs/base/levels/rdr3/vehicles.rpf/zz.yft"), None);
}

#[test]
fn a_folder_that_is_not_there_has_no_assets() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-game");
    for category in Category::ALL {
        assert!(catalogue(category, &dir).is_empty());
    }
}
