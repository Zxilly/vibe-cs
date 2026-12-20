use std::sync::Arc;

use crate::{
    animation_rig::PlayerAnimManager,
    scene::{SceneFrameSnapshot, active_pov_player},
};

use super::{NativeSceneEngine, types::DEFAULT_VIEWPORT_ID};

impl NativeSceneEngine {
    pub fn set_snapshot(&mut self, snap: SceneFrameSnapshot) {
        self.set_snapshot_for(DEFAULT_VIEWPORT_ID, snap);
    }

    pub fn set_snapshot_for(&mut self, viewport_id: &str, snap: SceneFrameSnapshot) {
        if self
            .session(viewport_id)
            .is_none_or(|session| session.replay.is_none())
        {
            self.ingest_snapshot(viewport_id, snap);
        }
    }

    pub(super) fn ingest_snapshot(&mut self, viewport_id: &str, mut snap: SceneFrameSnapshot) {
        let session = self.ensure_viewport(viewport_id);
        let round_changed = session.snapshot.round_number != snap.round_number;
        let seeked_back = snap.tick < session.snapshot.tick;
        let previous_pov =
            active_pov_player(session.camera.mode, &session.snapshot).map(|p| p.id.clone());
        let replaced_history = session.round_decals.ingest(
            &mut snap,
            &mut session.camera,
            round_changed || seeked_back,
        );
        // Pause/resume snaps the native clock a few ticks back onto the UI timeline. That resync is
        // not a seek: keep gait phase and body-yaw lag (the manager still resets on real scrubs).
        let anim_seek = session.snapshot.tick - snap.tick > PlayerAnimManager::RESYNC_JITTER_TICKS;
        if round_changed || anim_seek {
            session.anim_manager.clear();
        }
        session.smoke_fields.ingest(&mut snap.utilities);

        let new_roster = round_changed || replaced_history || session.snapshot.players.is_empty();
        let pov = active_pov_player(session.camera.mode, &snap);
        let preload_pov = new_roster || pov.map(|p| p.id.as_str()) != previous_pov.as_deref();
        session.snapshot = Arc::new(snap);
        if (new_roster || preload_pov) && self.asset_store.is_some() && !self.sync_cosmetic_loads {
            let session = self.sessions.get(viewport_id).expect("viewport exists");
            let mode = session.camera.mode;
            let snapshot = Arc::clone(&session.snapshot);
            if preload_pov && let Some(player) = active_pov_player(mode, &snapshot) {
                self.preload_player_cosmetics(player, true);
            }
            if new_roster {
                for player in &snapshot.players {
                    self.preload_player_cosmetics(player, false);
                }
            }
        }
    }

    fn preload_player_cosmetics(
        &mut self,
        player: &crate::scene::RenderPlayerState,
        first_person: bool,
    ) {
        let _ = self.resolve_player_agent(player, first_person);
        let _ = self.resolve_weapon_model(
            player.weapon.as_deref(),
            player.weapon_item_def,
            player.weapon_paint.as_ref(),
            &player.weapon_stickers,
            player.weapon_stattrak,
            player.weapon_nametag.as_deref(),
            player.weapon_charm.as_ref(),
            first_person,
            Some(&player.team),
        );
        for weapon in &player.inventory {
            let _ = self.resolve_weapon_model(
                weapon.name.as_deref(),
                Some(weapon.item_def),
                weapon.paint.as_ref(),
                &weapon.stickers,
                weapon.stattrak,
                weapon.nametag.as_deref(),
                weapon.charm.as_ref(),
                first_person,
                Some(&player.team),
            );
        }
    }
}
