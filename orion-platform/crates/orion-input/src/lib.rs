//! Input for the guest: four pad slots, each fed by a controller, by the
//! keyboard (slot 0 only, and only while this program's window is in front),
//! or by a script that plays recorded states back at fixed times so a test
//! can check what the guest saw.

use std::time::Instant;

use orion_abi::{PadState, pad};
use serde::{Deserialize, Serialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP, VIRTUAL_KEY,
};
use windows::Win32::UI::Input::XboxController::{XINPUT_GAMEPAD, XINPUT_STATE, XInputGetState};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

pub const SOURCE_NONE: u32 = 0;
pub const SOURCE_CONTROLLER: u32 = 1;
pub const SOURCE_KEYBOARD: u32 = 2;
pub const SOURCE_SCRIPT: u32 = 3;

/// One moment of a script: from `at_ms` on, `slot` holds this state.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ScriptStep {
    pub at_ms: u64,
    #[serde(default)]
    pub slot: u32,
    /// Button names: a b x y up down left right start back lb rb l3 r3.
    #[serde(default)]
    pub buttons: Vec<String>,
    #[serde(default)]
    pub left_x: f32,
    #[serde(default)]
    pub left_y: f32,
    #[serde(default)]
    pub right_x: f32,
    #[serde(default)]
    pub right_y: f32,
    #[serde(default)]
    pub left_trigger: f32,
    #[serde(default)]
    pub right_trigger: f32,
}

pub fn button_named(name: &str) -> Option<u32> {
    Some(match name {
        "a" => pad::A,
        "b" => pad::B,
        "x" => pad::X,
        "y" => pad::Y,
        "up" => pad::UP,
        "down" => pad::DOWN,
        "left" => pad::LEFT,
        "right" => pad::RIGHT,
        "start" => pad::START,
        "back" => pad::BACK,
        "lb" => pad::LB,
        "rb" => pad::RB,
        "l3" => pad::L3,
        "r3" => pad::R3,
        _ => return None,
    })
}

pub fn parse_script(text: &str) -> Result<Vec<ScriptStep>, String> {
    let mut steps: Vec<ScriptStep> = serde_json::from_str(text).map_err(|e| format!("the input script is not valid: {e}"))?;
    for step in &steps {
        if step.slot >= pad::SLOTS {
            return Err(format!("the input script names slot {}; there are {}", step.slot, pad::SLOTS));
        }
        if let Some(unknown) = step.buttons.iter().find(|b| button_named(b).is_none()) {
            return Err(format!("the input script names a button that does not exist: {unknown}"));
        }
    }
    steps.sort_by_key(|s| s.at_ms);
    Ok(steps)
}

fn state_of(step: &ScriptStep) -> PadState {
    PadState {
        connected: 1,
        buttons: step.buttons.iter().filter_map(|b| button_named(b)).fold(0, |all, b| all | b),
        left_x: step.left_x.clamp(-1.0, 1.0),
        left_y: step.left_y.clamp(-1.0, 1.0),
        right_x: step.right_x.clamp(-1.0, 1.0),
        right_y: step.right_y.clamp(-1.0, 1.0),
        left_trigger: step.left_trigger.clamp(0.0, 1.0),
        right_trigger: step.right_trigger.clamp(0.0, 1.0),
        sequence: 0,
        source: SOURCE_SCRIPT,
    }
}

/// A stick with its dead zone removed and the rest stretched back to -1..=1.
pub fn stick(x: i16, y: i16, dead_zone: f32) -> (f32, f32) {
    let (x, y) = (f32::from(x) / 32767.0, f32::from(y) / 32767.0);
    let length = (x * x + y * y).sqrt();
    if length <= dead_zone {
        return (0.0, 0.0);
    }
    let scaled = ((length - dead_zone) / (1.0 - dead_zone)).min(1.0);
    ((x / length * scaled).clamp(-1.0, 1.0), (y / length * scaled).clamp(-1.0, 1.0))
}

fn trigger(value: u8) -> f32 {
    const THRESHOLD: f32 = 30.0;
    ((f32::from(value) - THRESHOLD) / (255.0 - THRESHOLD)).clamp(0.0, 1.0)
}

fn from_controller(gamepad: &XINPUT_GAMEPAD) -> PadState {
    const MAP: [(u16, u32); 14] = [
        (0x1000, pad::A),
        (0x2000, pad::B),
        (0x4000, pad::X),
        (0x8000, pad::Y),
        (0x0001, pad::UP),
        (0x0002, pad::DOWN),
        (0x0004, pad::LEFT),
        (0x0008, pad::RIGHT),
        (0x0010, pad::START),
        (0x0020, pad::BACK),
        (0x0100, pad::LB),
        (0x0200, pad::RB),
        (0x0040, pad::L3),
        (0x0080, pad::R3),
    ];
    let (left_x, left_y) = stick(gamepad.sThumbLX, gamepad.sThumbLY, 7849.0 / 32767.0);
    let (right_x, right_y) = stick(gamepad.sThumbRX, gamepad.sThumbRY, 8689.0 / 32767.0);
    PadState {
        connected: 1,
        buttons: MAP.iter().filter(|(bit, _)| gamepad.wButtons.0 & bit != 0).fold(0, |all, (_, b)| all | b),
        left_x,
        left_y,
        right_x,
        right_y,
        left_trigger: trigger(gamepad.bLeftTrigger),
        right_trigger: trigger(gamepad.bRightTrigger),
        sequence: 0,
        source: SOURCE_CONTROLLER,
    }
}

fn this_program_is_in_front() -> bool {
    let mut process = 0u32;
    // SAFETY: plain queries; the out value is a live local.
    unsafe {
        let window = GetForegroundWindow();
        !window.is_invalid() && GetWindowThreadProcessId(window, Some(&mut process)) != 0 && process == std::process::id()
    }
}

fn key(key: VIRTUAL_KEY) -> bool {
    // SAFETY: a plain query.
    unsafe { GetAsyncKeyState(i32::from(key.0)) as u16 & 0x8000 != 0 }
}

fn from_keyboard() -> PadState {
    let axis = |negative: bool, positive: bool| f32::from(u8::from(positive)) - f32::from(u8::from(negative));
    let letter = |c: char| key(VIRTUAL_KEY(c as u16));
    let mut buttons = 0;
    for (down, button) in [
        (key(VK_SPACE), pad::A),
        (key(VK_ESCAPE), pad::BACK),
        (key(VK_RETURN), pad::START),
        (key(VK_UP), pad::UP),
        (key(VK_DOWN), pad::DOWN),
        (key(VK_LEFT), pad::LEFT),
        (key(VK_RIGHT), pad::RIGHT),
    ] {
        if down {
            buttons |= button;
        }
    }
    PadState {
        connected: 1,
        buttons,
        left_x: axis(letter('A'), letter('D')),
        left_y: axis(letter('S'), letter('W')),
        source: SOURCE_KEYBOARD,
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct InputStats {
    pub polls: u64,
    pub state_changes: u64,
    pub controllers_seen: u32,
    pub scripted: bool,
}

pub struct Input {
    started: Instant,
    script: Option<Vec<ScriptStep>>,
    last: [PadState; pad::SLOTS as usize],
    stats: InputStats,
}

impl Input {
    pub fn new(script: Option<Vec<ScriptStep>>) -> Self {
        let stats = InputStats { scripted: script.is_some(), ..Default::default() };
        Self { started: Instant::now(), script, last: Default::default(), stats }
    }

    fn scripted(&self, slot: u32, at_ms: u64) -> PadState {
        self.script
            .iter()
            .flatten()
            .rfind(|step| step.slot == slot && step.at_ms <= at_ms)
            .map(state_of)
            .unwrap_or(PadState { source: SOURCE_SCRIPT, ..Default::default() })
    }

    fn live(&mut self, slot: u32) -> PadState {
        let mut state = XINPUT_STATE::default();
        // SAFETY: the out pointer is a live local.
        if unsafe { XInputGetState(slot, &mut state) } == 0 {
            self.stats.controllers_seen |= 1 << slot;
            return from_controller(&state.Gamepad);
        }
        if slot == 0 && this_program_is_in_front() {
            return from_keyboard();
        }
        PadState::default()
    }

    /// The state of a slot now. `None` for a slot that does not exist.
    pub fn poll(&mut self, slot: u32) -> Option<PadState> {
        self.poll_at(slot, self.started.elapsed().as_millis() as u64)
    }

    fn poll_at(&mut self, slot: u32, at_ms: u64) -> Option<PadState> {
        if slot >= pad::SLOTS {
            return None;
        }
        let mut state = if self.script.is_some() { self.scripted(slot, at_ms) } else { self.live(slot) };
        let last = &mut self.last[slot as usize];
        state.sequence = last.sequence;
        if state != *last {
            state.sequence = last.sequence.wrapping_add(1);
            self.stats.state_changes += 1;
        }
        *last = state;
        self.stats.polls += 1;
        Some(state)
    }

    pub fn stats(&self) -> InputStats {
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_plays_back_what_it_says_when_it_says() {
        let steps = parse_script(
            r#"[{"at_ms": 100, "buttons": ["a", "start"], "left_x": 0.5},
                {"at_ms": 0, "slot": 1, "right_trigger": 3.0},
                {"at_ms": 200}]"#,
        )
        .unwrap();
        let mut input = Input::new(Some(steps));
        let before = input.poll_at(0, 50).unwrap();
        assert_eq!((before.connected, before.buttons, before.source), (0, 0, SOURCE_SCRIPT));
        let pressed = input.poll_at(0, 100).unwrap();
        assert_eq!((pressed.buttons, pressed.left_x, pressed.connected), (pad::A | pad::START, 0.5, 1));
        assert_eq!(input.poll_at(0, 150).unwrap().sequence, pressed.sequence, "an unchanged state keeps its sequence");
        let released = input.poll_at(0, 200).unwrap();
        assert_eq!(released.buttons, 0);
        assert_ne!(released.sequence, pressed.sequence);
        assert_eq!(input.poll_at(1, 0).unwrap().right_trigger, 1.0, "values are clamped");
        assert_eq!(input.poll_at(4, 0), None);
        assert_eq!(input.stats().polls, 5);
    }

    #[test]
    fn scripts_with_mistakes_are_refused() {
        assert!(parse_script(r#"[{"at_ms": 0, "buttons": ["fire"]}]"#).unwrap_err().contains("fire"));
        assert!(parse_script(r#"[{"at_ms": 0, "slot": 9}]"#).is_err());
        assert!(parse_script(r#"[{"at_ms": 0, "typo": 1}]"#).is_err());
        assert!(parse_script("not json").is_err());
    }

    #[test]
    fn dead_zones_are_removed_and_the_rest_is_rescaled() {
        assert_eq!(stick(3000, -3000, 0.24), (0.0, 0.0));
        let (x, y) = stick(32767, 0, 0.24);
        assert!((x - 1.0).abs() < 1e-6 && y == 0.0);
        let (x, _) = stick(16384, 0, 0.24);
        assert!(x > 0.3 && x < 0.4, "{x}");
        assert_eq!((trigger(0), trigger(30), trigger(255)), (0.0, 0.0, 1.0));
    }

    #[test]
    fn live_polling_answers_for_every_slot_without_a_script() {
        let mut input = Input::new(None);
        for slot in 0..pad::SLOTS {
            assert!(input.poll(slot).is_some());
        }
        assert_eq!(input.poll(pad::SLOTS), None);
    }
}
