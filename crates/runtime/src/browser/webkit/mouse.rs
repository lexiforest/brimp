//! Per-page pointer state. Commit only positions acknowledged by WebKit.
use super::{AutomationError, Result, Value, json};

#[derive(Default)]
pub(super) struct MouseState {
    position: (f64, f64),
    buttons: Vec<&'static str>,
    modifiers: u8,
}

impl MouseState {
    pub fn perform(
        &mut self,
        interaction: &str,
        point: (f64, f64),
        button: &str,
        modifiers: u8,
        send: impl FnOnce(Value) -> Result<Value>,
    ) -> Result<()> {
        validate_point(point)?;
        let button = match button {
            "left" => "Left",
            "right" => "Right",
            "middle" => "Middle",
            "none" => "None",
            _ => return Err(AutomationError::InvalidInput("invalid mouse button".into())),
        };
        // macOS chooses moved versus dragged events from this button argument.
        let (button, modifiers) = if interaction == "Move" {
            (
                self.buttons.last().copied().unwrap_or("None"),
                self.modifiers,
            )
        } else {
            (button, modifiers)
        };
        let keys: Vec<_> = [(1, "Alt"), (2, "Control"), (4, "Meta"), (8, "Shift")]
            .into_iter()
            .filter(|(mask, _)| modifiers & mask != 0)
            .map(|(_, name)| name)
            .collect();
        let reply = send(json!({"position":{"x":point.0,"y":point.1},
            "button":button,"interaction":interaction,"modifiers":keys}))?;
        let position = &reply["position"];
        let acknowledged = position["x"]
            .as_f64()
            .zip(position["y"].as_f64())
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .ok_or_else(|| AutomationError::Internal("invalid WebKit mouse position".into()))?;
        self.position = acknowledged;
        match interaction {
            "Down" => {
                self.buttons.retain(|pressed| *pressed != button);
                self.buttons.push(button);
                self.modifiers = modifiers;
            }
            "Up" => {
                self.buttons.retain(|pressed| *pressed != button);
                self.modifiers = modifiers;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn move_to(
        &mut self,
        destination: (f64, f64),
        steps: u32,
        mut send: impl FnMut(Value) -> Result<Value>,
    ) -> Result<()> {
        validate_point(destination)?;
        let start = self.position;
        let steps = steps.max(1);
        for step in 1..=steps {
            let ratio = f64::from(step) / f64::from(steps);
            let point = if step == steps {
                destination
            } else {
                (
                    start.0 * (1.0 - ratio) + destination.0 * ratio,
                    start.1 * (1.0 - ratio) + destination.1 * ratio,
                )
            };
            self.perform("Move", point, "none", 0, &mut send)?;
        }
        Ok(())
    }
}

fn validate_point((x, y): (f64, f64)) -> Result<()> {
    if !x.is_finite() || !y.is_finite() {
        return Err(AutomationError::InvalidInput(
            "mouse coordinates must be finite".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ack(command: Value) -> Result<Value> {
        Ok(json!({"position":command["position"]}))
    }

    #[test]
    fn movement_uses_acknowledged_positions_including_selector_actions() {
        let mut mouse = MouseState::default();
        mouse
            .perform("SingleClick", (500., 500.), "left", 0, |_| {
                Ok(json!({"position":{"x":100.,"y":80.}}))
            })
            .unwrap();
        let mut points = Vec::new();
        mouse
            .move_to((160., 110.), 3, |command| {
                points.push(command["position"].clone());
                ack(command)
            })
            .unwrap();
        assert_eq!(
            points,
            vec![
                json!({"x":120.,"y":90.}),
                json!({"x":140.,"y":100.}),
                json!({"x":160.,"y":110.})
            ]
        );
    }

    #[test]
    fn cancelled_movement_retains_last_ack_and_does_not_send_remaining_steps() {
        let mut mouse = MouseState::default();
        let mut calls = 0;
        let result = mouse.move_to((100., 50.), 5, |command| {
            calls += 1;
            if calls == 3 {
                return Err(AutomationError::Cancellation);
            }
            ack(command)
        });
        assert!(matches!(result, Err(AutomationError::Cancellation)));
        assert_eq!(calls, 3);
        assert_eq!(mouse.position, (40., 20.));
        let mut points = Vec::new();
        mouse
            .move_to((60., 30.), 2, |command| {
                points.push(command["position"].clone());
                ack(command)
            })
            .unwrap();
        assert_eq!(
            points,
            vec![json!({"x":50.,"y":25.}), json!({"x":60.,"y":30.})]
        );
    }

    #[test]
    fn dragging_preserves_buttons_and_modifier_mapping() {
        let mut mouse = MouseState::default();
        mouse
            .perform("Down", (10., 10.), "left", 1 | 4, |command| {
                assert_eq!(command["modifiers"], json!(["Alt", "Meta"]));
                ack(command)
            })
            .unwrap();
        mouse
            .move_to((30., 30.), 2, |command| {
                assert_eq!(command["button"], "Left");
                assert_eq!(command["modifiers"], json!(["Alt", "Meta"]));
                ack(command)
            })
            .unwrap();
        mouse.perform("Up", (30., 30.), "left", 0, ack).unwrap();
        mouse
            .move_to((40., 40.), 0, |command| {
                assert_eq!(command["button"], "None");
                assert_eq!(command["modifiers"], json!([]));
                ack(command)
            })
            .unwrap();
    }

    #[test]
    fn invalid_coordinates_and_failed_actions_leave_state_unchanged() {
        let mut mouse = MouseState::default();
        assert!(
            mouse
                .move_to((f64::NAN, 0.), 10, |_| panic!("must not send"))
                .is_err()
        );
        assert!(
            mouse
                .perform("Down", (10., 10.), "left", 0, |_| Err(
                    AutomationError::Closed
                ))
                .is_err()
        );
        assert_eq!(mouse.position, (0., 0.));
        assert!(mouse.buttons.is_empty());
    }
}
