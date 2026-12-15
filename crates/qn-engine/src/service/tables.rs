//! 3-D travel-time tables: registry, builds and progress.

use std::path::{Path, PathBuf};

use qn_core::{Station, StationId};
use qn_pipeline::models::ModelRegistry;

use crate::event::MessageView;

use super::{Actor, error_text, table_view, velocity_dir};

impl Actor {
    /// Opens this engine's table registry over the process's table service
    /// for its cache directory (docs/STATE.md P16): every engine asking for
    /// the same tables shares one build of each station.
    fn ensure_tables_registry(&mut self) -> Result<(), qn_pipeline::PipelineError> {
        if self.tables.is_none() {
            let velocity = velocity_dir(self.cfg.data_dir.as_deref());
            let service = self.table_registry.open(
                &velocity,
                &table_cache_dir(self.cfg.data_dir.as_deref()),
                self.cfg.table_params,
            )?;
            self.tables = Some(ModelRegistry::with_tables(velocity, service));
        }
        Ok(())
    }

    /// Silently queues background 3-D travel-time table builds for all known
    /// in-domain stations when `auto_build_tables3d` is enabled. Cached `.tt3d`
    /// files on disk load immediately without rebuilding.
    pub(super) fn auto_queue_tables(&mut self) {
        if !self.cfg.auto_build_tables3d || self.stations.is_empty() {
            return;
        }
        if let Err(err) = self.ensure_tables_registry() {
            log::warn!("tt3d: failed to initialize table cache: {err}");
            return;
        }
        let Some(registry) = self.tables.as_ref() else {
            return;
        };
        let queued = registry.request_tables(&self.stations);
        let progress = table_view(registry.table_progress());
        if queued > 0 {
            log::info!(
                "tt3d: auto-queued {queued} station(s) for background 3-D table build (ready={}/{})",
                progress.ready,
                progress.requested
            );
        }
        if self.session.tables_changed(progress) {
            self.emit_event();
        }
    }

    pub(super) fn build_tables(&mut self) {
        if let Err(err) = self.ensure_tables_registry() {
            self.session.set_message(error_text(err));
            self.emit_event();
            return;
        }
        let picked = self.pick_stations();
        let stations = if picked.is_empty() {
            self.stations.clone()
        } else {
            picked
        };
        if stations.is_empty() {
            self.session
                .set_message(MessageView::new("event.no_stations_for_tables"));
            self.emit_event();
            return;
        }
        let Some(registry) = self.tables.as_ref() else {
            return;
        };
        // Asked for explicitly: a station whose build failed is tried again.
        let queued = registry.retry_tables(&stations);
        let progress = table_view(registry.table_progress());
        self.session.set_tables(progress);
        self.session
            .set_message(MessageView::new("event.building_tables").arg("queued", queued));
        self.emit_event();
    }

    pub(super) fn refresh_tables(&mut self) {
        let Some(progress) = self
            .tables
            .as_ref()
            .map(|registry| registry.table_progress())
        else {
            return;
        };
        if self.session.tables_changed(table_view(progress)) {
            self.emit_event();
        }
    }

    pub(super) fn pick_stations(&self) -> Vec<Station> {
        let mut ids: Vec<StationId> = self
            .session
            .event()
            .picks
            .iter()
            .map(|pick| pick.nslc.station_id())
            .collect();
        ids.sort();
        ids.dedup();
        self.stations
            .iter()
            .filter(|station| ids.contains(&station.id))
            .cloned()
            .collect()
    }
}

/// Travel-time tables live under the app data directory. The temp directory
/// is only the fallback when no data directory was configured.
fn table_cache_dir(data_dir: Option<&Path>) -> PathBuf {
    match data_dir {
        Some(dir) => dir.join("tt-cache"),
        None => std::env::temp_dir().join("quakeneko-tt-cache"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_cache_uses_data_dir_and_temp_only_as_fallback() {
        let base = Path::new("/var/quakeneko");
        assert_eq!(table_cache_dir(Some(base)), base.join("tt-cache"));
        assert_eq!(
            table_cache_dir(None),
            std::env::temp_dir().join("quakeneko-tt-cache")
        );
    }
}
