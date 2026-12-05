//! Sky entities built in code: no game bytes are involved.

use super::{super::lighting::tests::entity, *};
use crate::test_support::kv3::string;

#[test]
fn shows_the_last_enabled_sky_of_the_skybox_before_the_maps() {
    let sky = |name: &str, extra: &[(&str, Kv3Value)]| {
        let mut values = vec![("skyname", string(name))];
        values.extend_from_slice(extra);
        entity("env_sky", &values)
    };
    let map = [sky("a", &[]), sky("b", &[])];
    let skybox = [
        sky("c", &[("enabled", Kv3Value::Bool(true))]),
        sky("d", &[("startdisabled", string("1"))]),
        sky("e", &[("enabled", string("0"))]),
        sky("", &[]),
        sky("f", &[("enabled", string("false"))]),
    ];
    let name =
        |sky: &[Entity], map: &[Entity]| shown(sky, map).map(|entity| entity.path("skyname"));
    assert_eq!(name(&skybox, &map).as_deref(), Some("c"));
    assert_eq!(name(&skybox[1..], &map).as_deref(), Some("b"));
    assert_eq!(name(&[], &[]), None);
}
