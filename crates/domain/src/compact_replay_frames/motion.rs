//! The whole-match worker and cache store this record up to a million times.
//! Preserve the server values exactly without charging a repeated set of field
//! names against the packet budget. Only the internal frame codec uses tuples.
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::ReplayMotion;

// Keep encode and decode order identical. The exhaustive pattern also makes a
// new ReplayMotion field a compile error until its position is specified.
macro_rules! motion_groups {
    ($($($field:ident),+);+ $(;)?) => {
        #[allow(clippy::ref_option, reason = "serde passes a reference to the field")]
        pub(super) fn serialize<S: Serializer>(
            motion: &Option<ReplayMotion>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            let Some(ReplayMotion { $($($field,)+)+ }) = motion else {
                return serializer.serialize_none();
            };
            ($(($($field,)+),)+).serialize(serializer)
        }

        pub(super) fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<ReplayMotion>, D::Error> {
            let ($(($($field,)+),)+) = Deserialize::deserialize(deserializer)?;
            Ok(Some(ReplayMotion { $($($field,)+)+ }))
        }
    };
}

motion_groups! {
    pawn_entity, airborne, on_ladder, planting, defusing, stride_phase;
    active_weapon_entity, weapon_switch_tick, weapon_draw_alt, weapon_inspect, active_weapon_ammo, reloading,
    silencer_on, needs_bolt_action, pin_pulled, throw_strength;
    scoped, zoom_level, fov_override, eye_offset_z, left_handed, viewmodel_fov, viewmodel_offset;
    aim_punch_pitch, aim_punch_yaw, view_punch, flash_onset_tick, flash_remaining, flash_max_alpha;
}
