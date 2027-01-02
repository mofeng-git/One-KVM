use super::keyboard::{char_to_key, key_name_to_canonical};
use crate::hid::{
    CanonicalKey, HidController, KeyEventType, KeyboardEvent, KeyboardModifiers, MouseButton,
    MouseEvent,
};
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    #[default]
    Left,
    Middle,
    Right,
}
impl From<Button> for MouseButton {
    fn from(b: Button) -> Self {
        match b {
            Button::Left => Self::Left,
            Button::Middle => Self::Middle,
            Button::Right => Self::Right,
        }
    }
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Click {
        x: f64,
        y: f64,
        #[serde(default)]
        button: Button,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    DoubleClick {
        x: f64,
        y: f64,
        #[serde(default)]
        button: Button,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    Move {
        x: f64,
        y: f64,
    },
    Drag {
        path: Vec<Point>,
        #[serde(default)]
        button: Button,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    Scroll {
        x: f64,
        y: f64,
        vertical_steps: i32,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    Type {
        text: String,
    },
    Keypress {
        /// Modifiers (ctrl, shift, alt, meta) plus one key: letters, digits, f1-f24, numpad, punctuation, or named keys (enter, esc, tab, arrows, etc.).
        keys: Vec<String>,
        #[serde(default = "default_hold")]
        hold_ms: u64,
    },
    Wait {
        ms: u64,
    },
}
fn default_hold() -> u64 {
    35
}
#[derive(Debug)]
pub(super) enum Step {
    Mouse(MouseEvent),
    Keyboard(KeyboardEvent),
    Pause(u64),
}
#[derive(Debug)]
pub(super) struct PreparedActions {
    pub actions: Vec<Vec<Step>>,
    pub needs_absolute_mouse: bool,
}

fn position(x: f64, y: f64) -> Result<Step, String> {
    if !x.is_finite() || !y.is_finite() || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return Err("Mouse coordinates must be finite numbers in [0,1]".into());
    }
    Ok(Step::Mouse(MouseEvent::move_abs(
        (x * 32767.0).round() as i32,
        (y * 32767.0).round() as i32,
    )))
}
fn key_steps(out: &mut Vec<Step>, key: CanonicalKey, modifiers: KeyboardModifiers, hold: u64) {
    out.push(Step::Keyboard(KeyboardEvent {
        event_type: KeyEventType::Down,
        key,
        modifiers,
    }));
    out.push(Step::Pause(hold));
    out.push(Step::Keyboard(KeyboardEvent {
        event_type: KeyEventType::Up,
        key,
        modifiers: KeyboardModifiers::default(),
    }));
}
fn parse_modifier(name: &str) -> Option<CanonicalKey> {
    match name.trim().to_lowercase().as_str() {
        "ctrl" | "control" | "controlleft" | "ctrlleft" => Some(CanonicalKey::ControlLeft),
        "shift" | "shiftleft" => Some(CanonicalKey::ShiftLeft),
        "alt" | "altleft" | "option" => Some(CanonicalKey::AltLeft),
        "meta" | "win" | "cmd" | "super" | "command" | "metaleft" | "winleft" => {
            Some(CanonicalKey::MetaLeft)
        }
        "controlright" | "ctrlright" => Some(CanonicalKey::ControlRight),
        "shiftright" => Some(CanonicalKey::ShiftRight),
        "altright" | "altgr" | "optionright" => Some(CanonicalKey::AltRight),
        "metaright" | "commandright" | "winright" => Some(CanonicalKey::MetaRight),
        _ => None,
    }
}
fn set_modifier_bit(mods: &mut KeyboardModifiers, key: CanonicalKey) {
    match key {
        CanonicalKey::ControlLeft => mods.left_ctrl = true,
        CanonicalKey::ShiftLeft => mods.left_shift = true,
        CanonicalKey::AltLeft => mods.left_alt = true,
        CanonicalKey::MetaLeft => mods.left_meta = true,
        CanonicalKey::ControlRight => mods.right_ctrl = true,
        CanonicalKey::ShiftRight => mods.right_shift = true,
        CanonicalKey::AltRight => mods.right_alt = true,
        CanonicalKey::MetaRight => mods.right_meta = true,
        _ => {}
    }
}
fn parse_action_modifiers(modifiers: &[String]) -> Result<Vec<CanonicalKey>, String> {
    if modifiers.len() > 8 {
        return Err("At most 8 modifier keys per action".into());
    }
    let mut parsed = Vec::with_capacity(modifiers.len());
    for name in modifiers {
        let key =
            parse_modifier(name).ok_or_else(|| format!("Unsupported modifier name: {name}"))?;
        if parsed.contains(&key) {
            return Err(format!("Duplicate modifier: {name}"));
        }
        parsed.push(key);
    }
    Ok(parsed)
}
/// Wrap an action with stateless modifier key down/up events. No modifier
/// state is carried across calls.
fn wrap_modifiers(modifiers: Vec<CanonicalKey>, inner: Vec<Step>) -> Vec<Step> {
    if modifiers.is_empty() {
        return inner;
    }
    let mut steps = Vec::with_capacity(inner.len() + modifiers.len() * 2);
    for &key in &modifiers {
        steps.push(Step::Keyboard(KeyboardEvent::key_down(
            key,
            KeyboardModifiers::default(),
        )));
    }
    steps.extend(inner);
    for &key in modifiers.iter().rev() {
        steps.push(Step::Keyboard(KeyboardEvent::key_up(
            key,
            KeyboardModifiers::default(),
        )));
    }
    steps
}
fn click_steps(button: Button, count: usize) -> Vec<Step> {
    let mut steps = Vec::with_capacity(count * 4);
    for _ in 0..count {
        steps.push(Step::Mouse(MouseEvent::button_down(button.into())));
        steps.push(Step::Pause(35));
        steps.push(Step::Mouse(MouseEvent::button_up(button.into())));
        steps.push(Step::Pause(35));
    }
    steps
}
fn chord(keys: &[String]) -> Result<(CanonicalKey, KeyboardModifiers), String> {
    if keys.is_empty() || keys.len() > 5 {
        return Err("keypress requires modifiers and one ordinary key".into());
    }
    let mut mods = KeyboardModifiers::default();
    let mut key = None;
    let mut modifier_key = None;
    for name in keys {
        if let Some(modifier) = parse_modifier(name) {
            set_modifier_bit(&mut mods, modifier);
            modifier_key = Some(modifier);
            continue;
        }
        let parsed = key_name_to_canonical(name)
            .or_else(|| {
                let mut chars = name.chars();
                let ch = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                let (key, implied) = char_to_key(ch)?;
                mods.left_shift |= implied.left_shift;
                Some(key)
            })
            .ok_or("Unsupported key name")?;
        if key.replace(parsed).is_some() {
            return Err("Only one ordinary key per keypress is supported".into());
        }
    }
    Ok((key.or(modifier_key).ok_or("No key provided")?, mods))
}

pub(super) fn prepare(actions: Vec<Action>) -> Result<PreparedActions, String> {
    if actions.is_empty() || actions.len() > 32 {
        return Err("Provide between 1 and 32 actions".into());
    }
    let mut prepared = PreparedActions {
        actions: Vec::new(),
        needs_absolute_mouse: false,
    };
    let mut characters = 0;
    let mut duration = 0u64;
    for action in actions {
        let mut steps = Vec::new();
        match action {
            Action::Click {
                x,
                y,
                button,
                modifiers,
            } => {
                let mods = parse_action_modifiers(&modifiers)?;
                let mut inner = vec![position(x, y)?];
                inner.extend(click_steps(button, 1));
                steps.extend(wrap_modifiers(mods, inner));
                prepared.needs_absolute_mouse = true;
            }
            Action::DoubleClick {
                x,
                y,
                button,
                modifiers,
            } => {
                let mods = parse_action_modifiers(&modifiers)?;
                let mut inner = vec![position(x, y)?];
                inner.extend(click_steps(button, 2));
                steps.extend(wrap_modifiers(mods, inner));
                prepared.needs_absolute_mouse = true;
            }
            Action::Move { x, y } => {
                steps.push(position(x, y)?);
                prepared.needs_absolute_mouse = true;
            }
            Action::Drag {
                path,
                button,
                modifiers,
            } => {
                if path.len() < 2 || path.len() > 128 {
                    return Err("Drag path needs 2 to 128 points".into());
                }
                let mods = parse_action_modifiers(&modifiers)?;
                let mut inner = Vec::new();
                for (i, p) in path.into_iter().enumerate() {
                    inner.push(position(p.x, p.y)?);
                    if i == 0 {
                        inner.push(Step::Mouse(MouseEvent::button_down(button.into())));
                    }
                    inner.push(Step::Pause(35));
                }
                inner.push(Step::Mouse(MouseEvent::button_up(button.into())));
                steps.extend(wrap_modifiers(mods, inner));
                prepared.needs_absolute_mouse = true;
            }
            Action::Scroll {
                x,
                y,
                vertical_steps,
                modifiers,
            } => {
                if !(-100..=100).contains(&vertical_steps) {
                    return Err("vertical_steps must be between -100 and 100".into());
                }
                let mods = parse_action_modifiers(&modifiers)?;
                let mut inner = vec![position(x, y)?];
                for _ in 0..vertical_steps.unsigned_abs() {
                    // The device wheel convention is positive up; public MCP is positive down.
                    inner.push(Step::Mouse(MouseEvent::scroll(
                        -vertical_steps.signum() as i8
                    )));
                    inner.push(Step::Pause(35));
                }
                steps.extend(wrap_modifiers(mods, inner));
                prepared.needs_absolute_mouse = true;
            }
            Action::Type { text } => {
                characters += text.chars().count();
                if characters > 256 {
                    return Err("At most 256 characters per batch".into());
                }
                for ch in text.chars() {
                    let (key, mods) = char_to_key(ch).ok_or(
                        "Text must use the US keyboard ASCII mapping (including newline and tab)",
                    )?;
                    key_steps(&mut steps, key, mods, 35);
                }
            }
            Action::Keypress { keys, hold_ms } => {
                if hold_ms > 5000 {
                    return Err("hold_ms must not exceed 5000".into());
                }
                let (key, mods) = chord(&keys)?;
                key_steps(&mut steps, key, mods, hold_ms);
            }
            Action::Wait { ms } => {
                if ms > 5000 {
                    return Err("wait ms must not exceed 5000".into());
                }
                steps.push(Step::Pause(ms));
            }
        }
        steps.push(Step::Pause(120));
        duration += steps
            .iter()
            .map(|s| match s {
                Step::Pause(ms) => *ms,
                _ => 1,
            })
            .sum::<u64>();
        if duration > 25_000 {
            return Err("Batch duration exceeds 25 seconds before hardware delays".into());
        }
        prepared.actions.push(steps);
    }
    Ok(prepared)
}

pub(super) async fn execute(hid: &HidController, steps: Vec<Step>) -> crate::Result<()> {
    for step in steps {
        match step {
            Step::Mouse(event) => hid.send_mouse_confirmed(event).await?,
            Step::Keyboard(event) => hid.send_keyboard_confirmed(event).await?,
            Step::Pause(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_entire_batch_before_any_hid_input() {
        assert!(prepare(vec![
            Action::Type {
                text: "valid".into()
            },
            Action::Type {
                text: "中文".into()
            }
        ])
        .is_err());
        assert!(prepare(vec![Action::Move {
            x: f64::NAN,
            y: 0.5
        }])
        .is_err());
        assert!(prepare(vec![Action::Move { x: 1.01, y: 0.5 }]).is_err());
        assert!(chord(&["ctrl".into(), "unknown".into()]).is_err());
        assert!(chord(&["a".into(), "b".into()]).is_err());
        assert!(chord(&["ctrl".into(), "alt".into(), "delete".into()]).is_ok());
    }
    #[test]
    fn uses_full_hid_range_and_bounded_waits() {
        let actions = prepare(vec![Action::Move { x: 1.0, y: 0.0 }]).unwrap();
        match &actions.actions[0][0] {
            Step::Mouse(event) => assert_eq!((event.x, event.y), (32767, 0)),
            _ => panic!(),
        }
        assert!(prepare((0..6).map(|_| Action::Wait { ms: 5000 }).collect()).is_err());
        assert!(prepare(vec![Action::Type {
            text: "x".repeat(257)
        }])
        .is_err());
    }

    #[test]
    fn pointer_modifiers_are_stateless_and_validated() {
        let prepared = prepare(vec![
            Action::Click {
                x: 0.5,
                y: 0.5,
                button: Button::Left,
                modifiers: vec!["ctrl".into(), "shift".into()],
            },
            Action::Scroll {
                x: 0.5,
                y: 0.5,
                vertical_steps: 1,
                modifiers: vec!["shift".into()],
            },
        ])
        .unwrap();
        let click = &prepared.actions[0];
        assert!(matches!(
            click.first(),
            Some(Step::Keyboard(event))
                if event.key == CanonicalKey::ControlLeft
                    && event.event_type == KeyEventType::Down
        ));
        assert!(matches!(
            click.get(1),
            Some(Step::Keyboard(event))
                if event.key == CanonicalKey::ShiftLeft
                    && event.event_type == KeyEventType::Down
        ));
        let last_keyboard = click
            .iter()
            .rev()
            .find_map(|step| match step {
                Step::Keyboard(event) => Some(event),
                _ => None,
            })
            .unwrap();
        assert_eq!(last_keyboard.key, CanonicalKey::ControlLeft);
        assert_eq!(last_keyboard.event_type, KeyEventType::Up);
        let scroll = &prepared.actions[1];
        assert!(matches!(
            scroll.first(),
            Some(Step::Keyboard(event))
                if event.key == CanonicalKey::ShiftLeft
                    && event.event_type == KeyEventType::Down
        ));
        let last_keyboard = scroll
            .iter()
            .rev()
            .find_map(|step| match step {
                Step::Keyboard(event) => Some(event),
                _ => None,
            })
            .unwrap();
        assert_eq!(last_keyboard.key, CanonicalKey::ShiftLeft);
        assert_eq!(last_keyboard.event_type, KeyEventType::Up);

        for action in [
            Action::Click {
                x: 0.5,
                y: 0.5,
                button: Button::Left,
                modifiers: vec!["unknown".into()],
            },
            Action::DoubleClick {
                x: 0.5,
                y: 0.5,
                button: Button::Left,
                modifiers: vec!["ctrl".into(), "control".into()],
            },
            Action::Drag {
                path: vec![Point { x: 0.1, y: 0.1 }, Point { x: 0.2, y: 0.2 }],
                button: Button::Left,
                modifiers: (0..9).map(|_| "shift".to_string()).collect(),
            },
        ] {
            assert!(prepare(vec![action]).is_err());
        }
    }

    #[test]
    fn accepts_extended_key_names() {
        for name in [
            "f13",
            "f24",
            "numlock",
            "num5",
            "numpadadd",
            "decimal",
            "divide",
            "multiply",
            "subtract",
            "scrolllock",
            "pause",
            "apps",
            "intlbackslash",
            "leftbracket",
            "quote",
            "backtick",
            "pgup",
            "pgdn",
            "prtsc",
            "ctrlleft",
            "winright",
        ] {
            assert!(
                prepare(vec![Action::Keypress {
                    keys: vec![name.into()],
                    hold_ms: 20,
                }])
                .is_ok(),
                "{name}"
            );
        }
    }
}
