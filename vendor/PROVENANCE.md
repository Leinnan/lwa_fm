puffin_egui: EmbarkStudios/puffin revision 7e08a533f9debfb7d051547263d2ab84c666314f; MIT/Apache-2.0 licenses retained. Dependencies adapted to egui 0.38.1; the UI source needed no changes. Core puffin remains pinned to the same revision.

egui_mev_data_core: Leinnan/egui_mev_toolkit revision a07970f68c50847084dab774391994997cf71c93 (MIT/Apache-2.0). The local patch adds path-keyed row batches and row tooltip updates for plugin results. The renderer and other toolkit crates stay at this revision.

egui_taffy: PPakalns/egui_taffy 0.16.0; MIT license retained. The published crate requires egui 0.37 and no newer release targets 0.38, so the local copy changes only the egui requirement and removes its development-only section. UI layout code in the application uses the alignment constants introduced by its taffy 0.15.1 dependency.
