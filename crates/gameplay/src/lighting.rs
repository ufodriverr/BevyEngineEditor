//! Script events for lighting: `probe_render(probe)` renders a Realtime
//! reflection probe now (Unity's `ReflectionProbe.RenderProbe`, for Refresh
//! Mode Via Scripting). A time of day needs nothing extra: a script that
//! turns the sun makes the procedural sky (and its light) again.

use bevy::prelude::*;
use editor_runtime::lighting::probe::{CapturePurpose, ProbeMode, ProbeRenderRequest, ReflectionProbe};
use editor_scripting::ScriptEvent;

use crate::{GameplaySystems, event_target};

fn handle_probe_events(
    mut events: MessageReader<ScriptEvent>,
    probes: Query<(Entity, Option<&Name>, &ReflectionProbe)>,
    mut requests: MessageWriter<ProbeRenderRequest>,
) {
    for ev in events.read() {
        if ev.name != "probe_render" {
            continue;
        }
        let Some(target) = event_target(&ev.data) else { continue };
        let mut found = false;
        for (probe, _, settings) in probes.iter().filter(|(e, n, _)| target.matches(*e, *n)) {
            found = true;
            if settings.mode != ProbeMode::Realtime {
                warn_once!("probe_render: the ReflectionProbe {target} is Baked (only Realtime probes render while playing)");
                continue;
            }
            requests.write(ProbeRenderRequest { probe, purpose: CapturePurpose::Realtime });
        }
        if !found {
            warn_once!("probe_render: no ReflectionProbe {target}");
        }
    }
}

pub(crate) fn build(app: &mut App) {
    app.add_systems(Update, handle_probe_events.in_set(GameplaySystems::ScriptEvents));
}
