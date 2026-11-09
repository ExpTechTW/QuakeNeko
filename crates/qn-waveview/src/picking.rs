//! Pick interaction as a pure state machine: input events in, [`PickAction`]s
//! out. Nothing here draws or mutates picks — the app owns the picks and
//! applies the actions (typically right after the widget's `show`).
//!
//! | input | effect |
//! |---|---|
//! | key P / S over a channel | [`PickAction::Place`] at the cursor time (or [`PickAction::Move`] of the existing pick of that phase when `replace_same_phase`) |
//! | press on a marker | selects it ([`PickAction::Select`]) |
//! | drag a marker | live preview, [`PickAction::Move`] on release |
//! | Alt-drag a marker | live preview, [`PickAction::SetUncertainty`] (= distance from the pick) on release |
//! | U / D / N | [`PickAction::SetPolarity`] on the selected (else hovered) pick |
//! | 0 – 4 | [`PickAction::SetWeight`] |
//! | Delete / Backspace | [`PickAction::Delete`] |
//! | Esc | cancels a drag, else deselects |
//! | click on empty space | deselects |
//!
//! Every binding is optional and may carry modifiers ([`PickKey`]); a key press matches a
//! binding only with exactly its modifiers, so `P` never fires on Ctrl+P and app shortcuts
//! keep working.

use egui::{Key, Modifiers};
use qn_core::{Epoch, Phase, Pick, Polarity};
use serde::{Deserialize, Serialize};

/// A key with modifiers (`P`, `Shift+S`, `Mod+1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PickKey {
    pub key: Key,
    /// Modifiers as a pattern: [`Modifiers::COMMAND`] is ⌘ on macOS and Ctrl elsewhere;
    /// [`Modifiers::CTRL`] the Control key.
    #[serde(default)]
    pub modifiers: Modifiers,
}

impl PickKey {
    /// A key without modifiers.
    pub const fn plain(key: Key) -> Self {
        Self {
            key,
            modifiers: Modifiers::NONE,
        }
    }

    /// A key with modifiers.
    pub const fn new(modifiers: Modifiers, key: Key) -> Self {
        Self { key, modifiers }
    }

    /// Whether pressing `key` with `pressed` held is this binding: the same key, Alt and
    /// Ctrl/⌘ exactly (egui's [`Modifiers::matches_exact`]), and Shift exactly too, except
    /// that a binding without Shift accepts it on symbols usually typed with it (`+`, `?`…).
    pub fn matches(&self, key: Key, pressed: Modifiers) -> bool {
        if key != self.key {
            return false;
        }
        let m = self.modifiers;
        let shift_ok = pressed.shift == m.shift || (!m.shift && shift_insensitive(key));
        pressed.alt == m.alt && shift_ok && pressed.cmd_ctrl_matches(m)
    }
}

fn shift_insensitive(key: Key) -> bool {
    matches!(
        key,
        Key::Plus
            | Key::Equals
            | Key::Minus
            | Key::Colon
            | Key::Questionmark
            | Key::Exclamationmark
            | Key::Pipe
            | Key::OpenCurlyBracket
            | Key::CloseCurlyBracket
    )
}

/// Whether an optional binding matches a key press.
fn hit(binding: &Option<PickKey>, key: Key, pressed: Modifiers) -> bool {
    binding.is_some_and(|b| b.matches(key, pressed))
}

/// Key bindings and tuning for picking. Every slot may be unbound (`None`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickBindings {
    pub place_p: Option<PickKey>,
    pub place_s: Option<PickKey>,
    pub polarity_up: Option<PickKey>,
    pub polarity_down: Option<PickKey>,
    pub polarity_unknown: Option<PickKey>,
    /// Keys for weights 0–4.
    pub weights: [Option<PickKey>; 5],
    pub delete: Vec<PickKey>,
    pub deselect: Option<PickKey>,
    /// Held when pressing a marker to drag its uncertainty instead of its time.
    pub uncertainty_modifier: Modifiers,
    /// Placing a phase the channel already has moves that pick instead of adding one.
    pub replace_same_phase: bool,
    /// Pointer travel (px) before a press on a marker becomes a drag.
    pub drag_threshold_px: f32,
    /// Smallest uncertainty an Alt-drag can set, seconds.
    pub min_uncertainty: f64,
}

impl Default for PickBindings {
    fn default() -> Self {
        let k = |key| Some(PickKey::plain(key));
        Self {
            place_p: k(Key::P),
            place_s: k(Key::S),
            polarity_up: k(Key::U),
            polarity_down: k(Key::D),
            polarity_unknown: k(Key::N),
            weights: [
                k(Key::Num0),
                k(Key::Num1),
                k(Key::Num2),
                k(Key::Num3),
                k(Key::Num4),
            ],
            delete: vec![PickKey::plain(Key::Delete), PickKey::plain(Key::Backspace)],
            deselect: k(Key::Escape),
            uncertainty_modifier: Modifiers::ALT,
            replace_same_phase: true,
            drag_threshold_px: 3.0,
            min_uncertainty: 0.001,
        }
    }
}

/// A pick by position: `channel` indexes the channels passed to the widget,
/// `index` the picks of that channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PickTarget {
    pub channel: usize,
    pub index: usize,
}

/// What the user asked to do with picks.
#[derive(Clone, Debug, PartialEq)]
pub enum PickAction {
    /// Add a new pick.
    Place {
        channel: usize,
        phase: Phase,
        time: Epoch,
    },
    /// Move a pick to `time`.
    Move {
        target: PickTarget,
        time: Epoch,
    },
    SetUncertainty {
        target: PickTarget,
        uncertainty: f64,
    },
    SetPolarity {
        target: PickTarget,
        polarity: Polarity,
    },
    SetWeight {
        target: PickTarget,
        weight: u8,
    },
    Delete {
        target: PickTarget,
    },
    /// Selection changed (widget state, reported for convenience).
    Select(Option<PickTarget>),
}

/// Where the pointer is, in pick terms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickPointer {
    /// Channel under the pointer, if any.
    pub channel: Option<usize>,
    /// Time under the pointer.
    pub time: Epoch,
    /// Horizontal position (px), for the drag threshold.
    pub x: f32,
}

/// One input event.
#[derive(Clone, Debug, PartialEq)]
pub enum PickInput {
    /// Primary button pressed.
    Press {
        pointer: PickPointer,
        modifiers: Modifiers,
    },
    /// Pointer moved with the button held.
    Drag { pointer: PickPointer },
    /// Primary button released.
    Release { pointer: PickPointer },
    /// A click (press + release without drag) the press did not consume.
    Click { pointer: PickPointer },
    /// A key press, with the hover position if the pointer is over the widget.
    Key {
        key: Key,
        modifiers: Modifiers,
        pointer: Option<PickPointer>,
    },
    /// Abort any drag (e.g. focus lost).
    Cancel,
}

/// The picks currently shown, per channel in display order.
#[derive(Clone, Copy, Debug)]
pub struct PickScene<'a> {
    pub picks: &'a [&'a [Pick]],
    /// Horizontal scale of the time axis.
    pub px_per_sec: f64,
    /// Marker hit radius, px.
    pub hit_radius: f32,
}

impl PickScene<'_> {
    /// The pick at `t`, if it exists.
    pub fn get(&self, t: PickTarget) -> Option<&Pick> {
        self.picks.get(t.channel)?.get(t.index)
    }

    /// The marker nearest to the pointer on its channel within the hit radius.
    pub fn hit_test(&self, p: &PickPointer) -> Option<PickTarget> {
        let ch = p.channel?;
        let picks = self.picks.get(ch)?;
        let mut best: Option<(f64, usize)> = None;
        for (i, pk) in picks.iter().enumerate() {
            let d = ((pk.time - p.time) * self.px_per_sec).abs();
            if d.is_finite() && d <= self.hit_radius as f64 && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, i));
            }
        }
        best.map(|(_, index)| PickTarget { channel: ch, index })
    }
}

/// Result of feeding one input.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickOutcome {
    pub actions: Vec<PickAction>,
    /// The input was used by picking (the widget should not also pan etc.).
    pub consumed: bool,
}

/// A drag in progress, for drawing the marker where it will land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickPreview {
    pub target: PickTarget,
    /// New time (move drag).
    pub time: Option<Epoch>,
    /// New uncertainty (Alt-drag).
    pub uncertainty: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DragMode {
    Move,
    Uncertainty,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Idle,
    Pressed {
        target: PickTarget,
        x0: f32,
        grab: f64,
        base: Epoch,
        mode: DragMode,
    },
    Dragging {
        target: PickTarget,
        grab: f64,
        base: Epoch,
        mode: DragMode,
        value: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Selected {
    target: PickTarget,
    phase: Phase,
    time: Epoch,
}

/// The picking state machine. See the module docs.
#[derive(Clone, Debug)]
pub struct PickController {
    pub bindings: PickBindings,
    state: State,
    selected: Option<Selected>,
    pending: Option<(usize, Phase, Epoch)>,
}

impl Default for PickController {
    fn default() -> Self {
        Self::new(PickBindings::default())
    }
}

const SAME_TIME: f64 = 1e-6;

impl PickController {
    pub fn new(bindings: PickBindings) -> Self {
        Self {
            bindings,
            state: State::Idle,
            selected: None,
            pending: None,
        }
    }

    /// The selected pick.
    pub fn selected(&self) -> Option<PickTarget> {
        self.selected.map(|s| s.target)
    }

    /// Whether a marker is being dragged.
    pub fn is_dragging(&self) -> bool {
        matches!(self.state, State::Dragging { .. })
    }

    /// Whether a press on a marker is active (pressed or dragging).
    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// The drag in progress.
    pub fn preview(&self) -> Option<PickPreview> {
        match self.state {
            State::Dragging {
                target,
                mode: DragMode::Move,
                value,
                ..
            } => Some(PickPreview {
                target,
                time: Some(value),
                uncertainty: None,
            }),
            State::Dragging {
                target,
                mode: DragMode::Uncertainty,
                value,
                ..
            } => Some(PickPreview {
                target,
                time: None,
                uncertainty: Some(value),
            }),
            _ => None,
        }
    }

    /// Re-validates the selection against the current picks (indices may
    /// shift when the app edits its list) and selects a just-placed pick.
    pub fn sync(&mut self, scene: &PickScene<'_>) {
        if let Some((ch, phase, time)) = self.pending.take()
            && let Some(index) = find(scene, ch, phase, time)
        {
            let target = PickTarget { channel: ch, index };
            self.selected = Some(Selected {
                target,
                phase,
                time,
            });
        }
        if let Some(sel) = self.selected {
            let ok = scene
                .get(sel.target)
                .is_some_and(|p| p.phase == sel.phase && (p.time - sel.time).abs() < SAME_TIME);
            if !ok {
                self.selected =
                    find(scene, sel.target.channel, sel.phase, sel.time).map(|index| Selected {
                        target: PickTarget {
                            channel: sel.target.channel,
                            index,
                        },
                        ..sel
                    });
            }
        }
        // A drag whose pick vanished is abandoned.
        if let State::Pressed { target, .. } | State::Dragging { target, .. } = self.state
            && scene.get(target).is_none()
        {
            self.state = State::Idle;
        }
    }

    fn select(
        &mut self,
        scene: &PickScene<'_>,
        target: Option<PickTarget>,
        out: &mut Vec<PickAction>,
    ) {
        let new = target.and_then(|t| {
            scene.get(t).map(|p| Selected {
                target: t,
                phase: p.phase,
                time: p.time,
            })
        });
        if new.map(|s| s.target) != self.selected() {
            out.push(PickAction::Select(new.map(|s| s.target)));
        }
        self.selected = new;
    }

    /// The pick that key commands act on: the selection, else the hovered marker.
    fn key_target(
        &self,
        scene: &PickScene<'_>,
        pointer: Option<&PickPointer>,
    ) -> Option<PickTarget> {
        self.selected()
            .or_else(|| pointer.and_then(|p| scene.hit_test(p)))
    }

    /// Feeds one input event.
    pub fn handle(&mut self, scene: &PickScene<'_>, input: &PickInput) -> PickOutcome {
        let mut out = PickOutcome::default();
        match input {
            PickInput::Press { pointer, modifiers } => {
                if let Some(target) = scene.hit_test(pointer)
                    && let Some(pick) = scene.get(target)
                {
                    let mode = if modifiers.matches_logically(self.bindings.uncertainty_modifier)
                        && self.bindings.uncertainty_modifier != Modifiers::NONE
                    {
                        DragMode::Uncertainty
                    } else {
                        DragMode::Move
                    };
                    self.state = State::Pressed {
                        target,
                        x0: pointer.x,
                        grab: pointer.time - pick.time,
                        base: pick.time,
                        mode,
                    };
                    self.select(scene, Some(target), &mut out.actions);
                    out.consumed = true;
                }
            }
            PickInput::Drag { pointer } => match self.state {
                State::Pressed {
                    target,
                    x0,
                    grab,
                    base,
                    mode,
                } => {
                    out.consumed = true;
                    if (pointer.x - x0).abs() >= self.bindings.drag_threshold_px {
                        let value = self.drag_value(mode, pointer.time, grab, base);
                        self.state = State::Dragging {
                            target,
                            grab,
                            base,
                            mode,
                            value,
                        };
                    }
                }
                State::Dragging {
                    target,
                    grab,
                    base,
                    mode,
                    ..
                } => {
                    out.consumed = true;
                    let value = self.drag_value(mode, pointer.time, grab, base);
                    self.state = State::Dragging {
                        target,
                        grab,
                        base,
                        mode,
                        value,
                    };
                }
                State::Idle => {}
            },
            PickInput::Release { .. } => match std::mem::replace(&mut self.state, State::Idle) {
                State::Pressed { .. } => out.consumed = true,
                State::Dragging {
                    target,
                    mode,
                    value,
                    ..
                } => {
                    out.consumed = true;
                    match mode {
                        DragMode::Move => {
                            out.actions.push(PickAction::Move {
                                target,
                                time: value,
                            });
                            if let Some(sel) = self.selected.as_mut()
                                && sel.target == target
                            {
                                sel.time = value;
                            }
                        }
                        DragMode::Uncertainty => out.actions.push(PickAction::SetUncertainty {
                            target,
                            uncertainty: value,
                        }),
                    }
                }
                State::Idle => {}
            },
            PickInput::Click { pointer } => {
                if scene.hit_test(pointer).is_none() && self.selected.is_some() {
                    self.select(scene, None, &mut out.actions);
                }
            }
            PickInput::Key {
                key,
                modifiers,
                pointer,
            } => {
                self.handle_key(scene, *key, *modifiers, pointer.as_ref(), &mut out);
            }
            PickInput::Cancel => {
                out.consumed = self.is_active();
                self.state = State::Idle;
            }
        }
        out
    }

    fn drag_value(&self, mode: DragMode, t: Epoch, grab: f64, base: Epoch) -> f64 {
        match mode {
            DragMode::Move => t - grab,
            DragMode::Uncertainty => (t - base).abs().max(self.bindings.min_uncertainty),
        }
    }

    fn handle_key(
        &mut self,
        scene: &PickScene<'_>,
        key: Key,
        modifiers: Modifiers,
        pointer: Option<&PickPointer>,
        out: &mut PickOutcome,
    ) {
        let b = &self.bindings;
        if hit(&b.deselect, key, modifiers) {
            if self.is_active() {
                self.state = State::Idle;
                out.consumed = true;
            } else if self.selected.is_some() {
                self.select(scene, None, &mut out.actions);
                out.consumed = true;
            }
            return;
        }
        let phase = if hit(&b.place_p, key, modifiers) {
            Some(Phase::P)
        } else if hit(&b.place_s, key, modifiers) {
            Some(Phase::S)
        } else {
            None
        };
        if let Some(phase) = phase {
            let Some(p) = pointer else { return };
            let Some(channel) = p.channel else { return };
            if !p.time.is_finite() {
                return;
            }
            out.consumed = true;
            let existing = scene
                .picks
                .get(channel)
                .and_then(|ps| ps.iter().position(|pk| pk.phase == phase));
            match existing {
                Some(index) if b.replace_same_phase => {
                    let target = PickTarget { channel, index };
                    out.actions.push(PickAction::Move {
                        target,
                        time: p.time,
                    });
                    if self.selected() != Some(target) {
                        out.actions.push(PickAction::Select(Some(target)));
                    }
                    self.selected = Some(Selected {
                        target,
                        phase,
                        time: p.time,
                    });
                }
                _ => {
                    out.actions.push(PickAction::Place {
                        channel,
                        phase,
                        time: p.time,
                    });
                    self.pending = Some((channel, phase, p.time));
                }
            }
            return;
        }
        let polarity = if hit(&b.polarity_up, key, modifiers) {
            Some(Polarity::Up)
        } else if hit(&b.polarity_down, key, modifiers) {
            Some(Polarity::Down)
        } else if hit(&b.polarity_unknown, key, modifiers) {
            Some(Polarity::Unknown)
        } else {
            None
        };
        let weight = b
            .weights
            .iter()
            .position(|w| hit(w, key, modifiers))
            .map(|w| w as u8);
        let delete = b.delete.iter().any(|d| d.matches(key, modifiers));
        if polarity.is_none() && weight.is_none() && !delete {
            return;
        }
        let Some(target) = self.key_target(scene, pointer) else {
            return;
        };
        out.consumed = true;
        if let Some(polarity) = polarity {
            out.actions
                .push(PickAction::SetPolarity { target, polarity });
        } else if let Some(weight) = weight {
            out.actions.push(PickAction::SetWeight { target, weight });
        } else {
            out.actions.push(PickAction::Delete { target });
            if self.selected() == Some(target) {
                self.selected = None;
                out.actions.push(PickAction::Select(None));
            }
        }
    }
}

fn find(scene: &PickScene<'_>, channel: usize, phase: Phase, time: Epoch) -> Option<usize> {
    scene
        .picks
        .get(channel)?
        .iter()
        .position(|p| p.phase == phase && (p.time - time).abs() < SAME_TIME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::Nslc;

    fn pick(phase: Phase, t: f64) -> Pick {
        Pick::manual(Nslc::new("XX", "STA", "", "HHZ"), phase, t)
    }

    fn ptr(channel: usize, time: f64) -> PickPointer {
        // 100 px per second, x = time * 100.
        PickPointer {
            channel: Some(channel),
            time,
            x: (time * 100.0) as f32,
        }
    }

    fn key(k: Key) -> PickInput {
        PickInput::Key {
            key: k,
            modifiers: Modifiers::NONE,
            pointer: None,
        }
    }

    fn key_at(k: Key, p: PickPointer) -> PickInput {
        PickInput::Key {
            key: k,
            modifiers: Modifiers::NONE,
            pointer: Some(p),
        }
    }

    struct World {
        ch: Vec<Vec<Pick>>,
    }

    impl World {
        fn scene<'a>(&'a self, refs: &'a mut Vec<&'a [Pick]>) -> PickScene<'a> {
            refs.clear();
            refs.extend(self.ch.iter().map(|v| v.as_slice()));
            PickScene {
                picks: refs,
                px_per_sec: 100.0,
                hit_radius: 6.0,
            }
        }
    }

    /// Runs inputs against a world, applying actions like an app would.
    fn run(world: &mut World, c: &mut PickController, input: PickInput) -> PickOutcome {
        let out = {
            let mut refs = Vec::new();
            let scene = world.scene(&mut refs);
            c.sync(&scene);
            c.handle(&scene, &input)
        };
        for a in &out.actions {
            match *a {
                PickAction::Place {
                    channel,
                    phase,
                    time,
                } => world.ch[channel].push(pick(phase, time)),
                PickAction::Move { target, time } => {
                    world.ch[target.channel][target.index].time = time
                }
                PickAction::SetUncertainty {
                    target,
                    uncertainty,
                } => world.ch[target.channel][target.index].uncertainty = uncertainty,
                PickAction::SetPolarity { target, polarity } => {
                    world.ch[target.channel][target.index].polarity = polarity
                }
                PickAction::SetWeight { target, weight } => {
                    world.ch[target.channel][target.index].weight = weight
                }
                PickAction::Delete { target } => {
                    world.ch[target.channel].remove(target.index);
                }
                PickAction::Select(_) => {}
            }
        }
        let mut refs = Vec::new();
        c.sync(&world.scene(&mut refs));
        out
    }

    #[test]
    fn place_p_and_s_then_replace() {
        let mut w = World {
            ch: vec![vec![], vec![]],
        };
        let mut c = PickController::default();
        let out = run(&mut w, &mut c, key_at(Key::P, ptr(1, 10.0)));
        assert!(out.consumed);
        assert_eq!(
            out.actions,
            vec![PickAction::Place {
                channel: 1,
                phase: Phase::P,
                time: 10.0
            }]
        );
        assert_eq!(
            c.selected(),
            Some(PickTarget {
                channel: 1,
                index: 0
            }),
            "new pick selected"
        );
        run(&mut w, &mut c, key_at(Key::S, ptr(1, 12.0)));
        assert_eq!(w.ch[1].len(), 2);
        // P again on the same channel moves the existing P.
        let out = run(&mut w, &mut c, key_at(Key::P, ptr(1, 10.5)));
        assert_eq!(
            out.actions[0],
            PickAction::Move {
                target: PickTarget {
                    channel: 1,
                    index: 0
                },
                time: 10.5
            }
        );
        assert_eq!(w.ch[1].len(), 2);
        assert_eq!(
            c.selected(),
            Some(PickTarget {
                channel: 1,
                index: 0
            })
        );
        // Without replace a second P is added.
        c.bindings.replace_same_phase = false;
        run(&mut w, &mut c, key_at(Key::P, ptr(1, 11.0)));
        assert_eq!(w.ch[1].len(), 3);
    }

    #[test]
    fn place_needs_a_channel_and_plain_keys() {
        let mut w = World { ch: vec![vec![]] };
        let mut c = PickController::default();
        assert!(!run(&mut w, &mut c, key(Key::P)).consumed, "no pointer");
        let off = PickPointer {
            channel: None,
            time: 1.0,
            x: 0.0,
        };
        assert!(
            !run(&mut w, &mut c, key_at(Key::P, off)).consumed,
            "not over a channel"
        );
        let nan = PickPointer {
            channel: Some(0),
            time: f64::NAN,
            x: 0.0,
        };
        assert!(!run(&mut w, &mut c, key_at(Key::P, nan)).consumed);
        for m in [Modifiers::CTRL, Modifiers::COMMAND, Modifiers::ALT] {
            let i = PickInput::Key {
                key: Key::P,
                modifiers: m,
                pointer: Some(ptr(0, 1.0)),
            };
            assert!(!run(&mut w, &mut c, i).consumed, "{m:?}");
        }
        assert!(w.ch[0].is_empty());
        assert!(!run(&mut w, &mut c, key_at(Key::X, ptr(0, 1.0))).consumed);
    }

    #[test]
    fn click_selects_and_drag_moves() {
        let mut w = World {
            ch: vec![vec![pick(Phase::P, 10.0), pick(Phase::S, 20.0)]],
        };
        let mut c = PickController::default();
        // Press 3 px right of the S marker: hit.
        let out = run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 20.03),
                modifiers: Modifiers::NONE,
            },
        );
        assert!(out.consumed);
        let s = PickTarget {
            channel: 0,
            index: 1,
        };
        assert_eq!(out.actions, vec![PickAction::Select(Some(s))]);
        // Small jitter does not start a drag.
        let out = run(
            &mut w,
            &mut c,
            PickInput::Drag {
                pointer: ptr(0, 20.04),
            },
        );
        assert!(out.consumed && !c.is_dragging());
        let out = run(
            &mut w,
            &mut c,
            PickInput::Drag {
                pointer: ptr(0, 21.03),
            },
        );
        assert!(out.consumed && c.is_dragging());
        let pv = c.preview().unwrap();
        assert_eq!(pv.target, s);
        assert!((pv.time.unwrap() - 21.0).abs() < 1e-9, "grab offset kept");
        assert_eq!(w.ch[0][1].time, 20.0, "nothing applied during the drag");
        let out = run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 21.03),
            },
        );
        assert!(
            matches!(out.actions[..], [PickAction::Move { target, time }] if target == s && (time - 21.0).abs() < 1e-9)
        );
        assert!((w.ch[0][1].time - 21.0).abs() < 1e-9);
        assert_eq!(c.selected(), Some(s), "selection follows the moved pick");
        assert!(c.preview().is_none());
        // A press-release without movement is just a selection.
        let out = run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::NONE,
            },
        );
        assert_eq!(
            out.actions,
            vec![PickAction::Select(Some(PickTarget {
                channel: 0,
                index: 0
            }))]
        );
        let out = run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 10.0),
            },
        );
        assert!(out.consumed && out.actions.is_empty());
    }

    #[test]
    fn press_on_empty_space_is_not_consumed_and_click_deselects() {
        let mut w = World {
            ch: vec![vec![pick(Phase::P, 10.0)]],
        };
        let mut c = PickController::default();
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::NONE,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 10.0),
            },
        );
        assert!(c.selected().is_some());
        let out = run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 15.0),
                modifiers: Modifiers::NONE,
            },
        );
        assert!(!out.consumed && out.actions.is_empty());
        assert!(
            !run(
                &mut w,
                &mut c,
                PickInput::Drag {
                    pointer: ptr(0, 16.0)
                }
            )
            .consumed
        );
        assert!(
            !run(
                &mut w,
                &mut c,
                PickInput::Release {
                    pointer: ptr(0, 16.0)
                }
            )
            .consumed
        );
        let out = run(
            &mut w,
            &mut c,
            PickInput::Click {
                pointer: ptr(0, 15.0),
            },
        );
        assert_eq!(out.actions, vec![PickAction::Select(None)]);
        assert_eq!(c.selected(), None);
        // Clicking empty space with nothing selected does nothing.
        assert!(
            run(
                &mut w,
                &mut c,
                PickInput::Click {
                    pointer: ptr(0, 15.0)
                }
            )
            .actions
            .is_empty()
        );
        // A click that lands on a marker does not deselect.
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::NONE,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 10.0),
            },
        );
        assert!(
            run(
                &mut w,
                &mut c,
                PickInput::Click {
                    pointer: ptr(0, 10.0)
                }
            )
            .actions
            .is_empty()
        );
    }

    #[test]
    fn alt_drag_sets_uncertainty() {
        let mut w = World {
            ch: vec![vec![pick(Phase::P, 10.0)]],
        };
        let mut c = PickController::default();
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::ALT,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Drag {
                pointer: ptr(0, 9.75),
            },
        );
        assert_eq!(c.preview().unwrap().uncertainty, Some(0.25));
        assert_eq!(c.preview().unwrap().time, None);
        let out = run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 9.75),
            },
        );
        assert!(
            matches!(out.actions[..], [PickAction::SetUncertainty { uncertainty, .. }] if (uncertainty - 0.25).abs() < 1e-9)
        );
        assert_eq!(w.ch[0][0].time, 10.0, "time unchanged");
        // Dragging back onto the pick clamps to the minimum uncertainty.
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::ALT,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Drag {
                pointer: ptr(0, 10.05),
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Drag {
                pointer: ptr(0, 10.0),
            },
        );
        assert_eq!(c.preview().unwrap().uncertainty, Some(0.001));
    }

    #[test]
    fn escape_cancels_drag_then_deselects() {
        let mut w = World {
            ch: vec![vec![pick(Phase::P, 10.0)]],
        };
        let mut c = PickController::default();
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::NONE,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Drag {
                pointer: ptr(0, 11.0),
            },
        );
        assert!(c.is_dragging());
        let out = run(&mut w, &mut c, key(Key::Escape));
        assert!(out.consumed && out.actions.is_empty() && !c.is_dragging());
        let out = run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 11.0),
            },
        );
        assert!(
            out.actions.is_empty() && !out.consumed,
            "release after cancel does nothing"
        );
        assert_eq!(w.ch[0][0].time, 10.0);
        let out = run(&mut w, &mut c, key(Key::Escape));
        assert_eq!(out.actions, vec![PickAction::Select(None)]);
        assert!(!run(&mut w, &mut c, key(Key::Escape)).consumed);
        // Cancel aborts too.
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::NONE,
            },
        );
        assert!(run(&mut w, &mut c, PickInput::Cancel).consumed);
        assert!(!c.is_active());
    }

    #[test]
    fn polarity_weight_delete_on_selected_or_hovered() {
        let mut w = World {
            ch: vec![vec![pick(Phase::P, 10.0), pick(Phase::S, 20.0)]],
        };
        let mut c = PickController::default();
        // Nothing selected, pointer over the S marker → acts on S.
        run(&mut w, &mut c, key_at(Key::U, ptr(0, 20.0)));
        assert_eq!(w.ch[0][1].polarity, Polarity::Up);
        // Nothing selected and nothing hovered → ignored.
        assert!(!run(&mut w, &mut c, key_at(Key::D, ptr(0, 15.0))).consumed);
        assert!(!run(&mut w, &mut c, key(Key::D)).consumed);
        // Select P; keys act on it wherever the pointer is.
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::NONE,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 10.0),
            },
        );
        run(&mut w, &mut c, key_at(Key::D, ptr(0, 20.0)));
        assert_eq!(w.ch[0][0].polarity, Polarity::Down);
        run(&mut w, &mut c, key(Key::N));
        assert_eq!(w.ch[0][0].polarity, Polarity::Unknown);
        for (k, wt) in [(Key::Num3, 3), (Key::Num0, 0), (Key::Num4, 4)] {
            run(&mut w, &mut c, key(k));
            assert_eq!(w.ch[0][0].weight, wt);
        }
        let out = run(&mut w, &mut c, key(Key::Delete));
        assert_eq!(
            out.actions[0],
            PickAction::Delete {
                target: PickTarget {
                    channel: 0,
                    index: 0
                }
            }
        );
        assert_eq!(out.actions[1], PickAction::Select(None));
        assert_eq!(w.ch[0].len(), 1);
        assert_eq!(c.selected(), None);
        // Backspace deletes the hovered pick.
        run(&mut w, &mut c, key_at(Key::Backspace, ptr(0, 20.0)));
        assert!(w.ch[0].is_empty());
    }

    #[test]
    fn selection_survives_index_shifts_and_drops_when_gone() {
        let mut w = World {
            ch: vec![vec![pick(Phase::P, 10.0), pick(Phase::S, 20.0)]],
        };
        let mut c = PickController::default();
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 20.0),
                modifiers: Modifiers::NONE,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 20.0),
            },
        );
        assert_eq!(
            c.selected(),
            Some(PickTarget {
                channel: 0,
                index: 1
            })
        );
        // The app removes the P pick: S shifts to index 0.
        w.ch[0].remove(0);
        let mut refs = Vec::new();
        c.sync(&w.scene(&mut refs));
        assert_eq!(
            c.selected(),
            Some(PickTarget {
                channel: 0,
                index: 0
            })
        );
        // The app deletes S: selection drops.
        w.ch[0].clear();
        let mut refs = Vec::new();
        c.sync(&w.scene(&mut refs));
        assert_eq!(c.selected(), None);
    }

    #[test]
    fn drag_of_vanished_pick_is_abandoned() {
        let mut w = World {
            ch: vec![vec![pick(Phase::P, 10.0)]],
        };
        let mut c = PickController::default();
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 10.0),
                modifiers: Modifiers::NONE,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Drag {
                pointer: ptr(0, 11.0),
            },
        );
        w.ch[0].clear();
        let out = run(
            &mut w,
            &mut c,
            PickInput::Release {
                pointer: ptr(0, 11.0),
            },
        );
        assert!(out.actions.is_empty());
    }

    #[test]
    fn hit_test_picks_nearest_within_radius() {
        let picks = [pick(Phase::P, 10.0), pick(Phase::S, 10.04)];
        let refs: Vec<&[Pick]> = vec![&picks];
        let scene = PickScene {
            picks: &refs,
            px_per_sec: 100.0,
            hit_radius: 6.0,
        };
        assert_eq!(
            scene.hit_test(&ptr(0, 10.03)),
            Some(PickTarget {
                channel: 0,
                index: 1
            })
        );
        assert_eq!(
            scene.hit_test(&ptr(0, 9.99)),
            Some(PickTarget {
                channel: 0,
                index: 0
            })
        );
        assert_eq!(scene.hit_test(&ptr(0, 9.9)), None);
        assert_eq!(scene.hit_test(&ptr(1, 10.0)), None, "no such channel");
        assert_eq!(
            scene.hit_test(&PickPointer {
                channel: None,
                time: 10.0,
                x: 0.0
            }),
            None
        );
        assert!(
            scene
                .get(PickTarget {
                    channel: 0,
                    index: 5
                })
                .is_none()
        );
    }

    #[test]
    fn optional_bindings_with_modifiers() {
        let mut w = World { ch: vec![vec![]] };
        let mut c = PickController::new(PickBindings {
            place_p: None,
            place_s: Some(PickKey::new(Modifiers::SHIFT, Key::S)),
            polarity_up: Some(PickKey::new(Modifiers::COMMAND, Key::U)),
            ..Default::default()
        });
        let at = |k: Key, m: Modifiers| PickInput::Key {
            key: k,
            modifiers: m,
            pointer: Some(ptr(0, 1.0)),
        };
        // Unbound: P does nothing (there is no sentinel key to collide with).
        assert!(!run(&mut w, &mut c, at(Key::P, Modifiers::NONE)).consumed);
        // Shift+S places S; plain S does not.
        assert!(!run(&mut w, &mut c, at(Key::S, Modifiers::NONE)).consumed);
        assert!(run(&mut w, &mut c, at(Key::S, Modifiers::SHIFT)).consumed);
        assert_eq!(w.ch[0].len(), 1);
        // Mod+U (⌘ on macOS, Ctrl elsewhere) sets polarity; U alone and Alt+⌘+U do not.
        assert!(!run(&mut w, &mut c, at(Key::U, Modifiers::NONE)).consumed);
        let mac_cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
        assert!(!run(&mut w, &mut c, at(Key::U, mac_cmd | Modifiers::ALT)).consumed);
        assert!(run(&mut w, &mut c, at(Key::U, mac_cmd)).consumed);
        assert_eq!(w.ch[0][0].polarity, Polarity::Up);
        let pc_ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        run(&mut w, &mut c, at(Key::N, Modifiers::NONE));
        assert!(run(&mut w, &mut c, at(Key::U, pc_ctrl)).consumed);
        assert_eq!(w.ch[0][0].polarity, Polarity::Up);
        // Matching rules.
        let plus = PickKey::plain(Key::Plus);
        assert!(
            plus.matches(Key::Plus, Modifiers::SHIFT),
            "shift-insensitive symbol"
        );
        assert!(!PickKey::plain(Key::P).matches(Key::P, Modifiers::SHIFT));
        assert!(!PickKey::plain(Key::P).matches(Key::Q, Modifiers::NONE));
        let json = serde_json::to_string(&c.bindings).unwrap();
        assert_eq!(
            serde_json::from_str::<PickBindings>(&json).unwrap(),
            c.bindings
        );
    }

    #[test]
    fn custom_bindings_and_serde() {
        let k = |key| Some(PickKey::plain(key));
        let b = PickBindings {
            place_p: k(Key::Q),
            weights: [k(Key::A), k(Key::B), k(Key::C), k(Key::E), k(Key::F)],
            ..Default::default()
        };
        let json = serde_json::to_string(&b).unwrap();
        let back: PickBindings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, b);
        let mut w = World { ch: vec![vec![]] };
        let mut c = PickController::new(b);
        assert!(!run(&mut w, &mut c, key_at(Key::P, ptr(0, 1.0))).consumed);
        run(&mut w, &mut c, key_at(Key::Q, ptr(0, 1.0)));
        assert_eq!(w.ch[0].len(), 1);
        run(&mut w, &mut c, key(Key::C));
        assert_eq!(w.ch[0][0].weight, 2);
        // A disabled uncertainty modifier never enters uncertainty mode.
        let mut c = PickController::new(PickBindings {
            uncertainty_modifier: Modifiers::NONE,
            ..Default::default()
        });
        run(
            &mut w,
            &mut c,
            PickInput::Press {
                pointer: ptr(0, 1.0),
                modifiers: Modifiers::NONE,
            },
        );
        run(
            &mut w,
            &mut c,
            PickInput::Drag {
                pointer: ptr(0, 2.0),
            },
        );
        assert!(c.preview().unwrap().time.is_some());
    }
}
