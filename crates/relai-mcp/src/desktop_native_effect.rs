//! Dispatch only from the live, single-use owner-issued desktop action turn.
//! The host supplies the retained target/observation and its exact current
//! request. No public JSON, PID, alias or window handle can mint a turn.
use crate::{
    computer_observe_windows::{self as computer, WindowIdentity},
    desktop_action_turn::{DesktopAction, Request},
};
use relai_config_domain::ConfigLocation;
use serde_json::{Map, Value};
use std::time::Instant;

type Check<'a> = &'a mut dyn FnMut() -> Result<(), &'static str>;
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";

pub(crate) enum NativeEffect<'a> {
    AppTargets {
        window_id: Option<&'a str>,
        binding: Option<&'a WindowIdentity>,
        deadline: Instant,
        canceled: &'a dyn Fn() -> bool,
    },
    Clipboard(&'a Map<String, Value>),
    Visual {
        app: &'a str,
        target: &'a WindowIdentity,
        display: Option<&'a str>,
        action: computer::VisualAction<'a>,
        deadline: Instant,
        canceled: &'a dyn Fn() -> bool,
    },
    Activate {
        app: &'a str,
        target: &'a WindowIdentity,
        member: &'a Value,
        max: usize,
        deadline: Instant,
        canceled: &'a dyn Fn() -> bool,
    },
    SetValue {
        target: &'a WindowIdentity,
        member: &'a Value,
        max: usize,
        text: &'a str,
        deadline: Instant,
        canceled: &'a dyn Fn() -> bool,
    },
    Pointer {
        app: &'a str,
        target: &'a WindowIdentity,
        verb: &'a str,
        args: &'a Value,
        observation: Option<&'a Value>,
        deadline: Instant,
        canceled: &'a dyn Fn() -> bool,
    },
    Keyboard {
        app: &'a str,
        target: &'a WindowIdentity,
        verb: &'a str,
        args: &'a Value,
        deadline: Instant,
        canceled: &'a dyn Fn() -> bool,
    },
}

fn pointer_name(action: DesktopAction) -> Option<&'static str> {
    use DesktopAction::*;
    match action {
        Move => Some("move"),
        Click => Some("click"),
        DoubleClick => Some("double_click"),
        RightClick => Some("right_click"),
        Drag => Some("drag"),
        Scroll => Some("scroll"),
        _ => None,
    }
}

fn keyboard_name(action: DesktopAction) -> Option<&'static str> {
    use DesktopAction::*;
    match action {
        Type => Some("type"),
        Key => Some("key"),
        Hotkey => Some("hotkey"),
        _ => None,
    }
}

fn apply(
    action: DesktopAction,
    effect: &NativeEffect<'_>,
    before: Check<'_>,
    recheck: Check<'_>,
) -> Result<Value, &'static str> {
    use DesktopAction::*;
    match (action, effect) {
        (AppTargets, NativeEffect::AppTargets { window_id, binding, deadline, canceled }) =>
            computer::targets::list(*window_id, *binding, *deadline, *canceled, before),
        (ClipboardRead | ClipboardWrite, NativeEffect::Clipboard(args))
            if args.get("action").and_then(Value::as_str) == Some(
                if action == ClipboardRead { "clipboard_read" } else { "clipboard_write" }
            ) =>
        {
            crate::desktop_clipboard::call(args, before, recheck)
        }
        (Observe | Screenshot | WaitForChange | WaitForStable, NativeEffect::Visual {
            app, target, display, action: kind, deadline, canceled,
        }) if matches!(
            (action, kind),
            (Observe, computer::VisualAction::Observe { .. })
                | (Screenshot, computer::VisualAction::Screenshot)
                | (WaitForChange, computer::VisualAction::WaitForChange { .. })
                | (WaitForStable, computer::VisualAction::WaitForStable { .. })
        ) =>
        {
            computer::visual(
                app, target, *display, *kind, *deadline, || canceled(), before, recheck
            )?.into_host_value()
        }
        (Activate, NativeEffect::Activate {
            app, target, member, max, deadline, canceled,
        }) =>
        {
            computer::pointer::activate(
                app, target, member, *max, *deadline, &|| canceled(), before, recheck
            )
        }
        (SetValue, NativeEffect::SetValue {
            target, member, max, text, deadline, canceled,
        }) =>
        {
            computer::input::set_value(
                target, member, *max, text, *deadline, &|| canceled(), before, recheck
            )
        }
        (action, NativeEffect::Pointer {
            app, target, verb, args, observation, deadline, canceled,
        }) if pointer_name(action) == Some(*verb) =>
        {
            computer::pointer::execute(
                app, target, verb, args, *observation, *deadline, &|| canceled(),
                before, recheck
            )
        }
        (action, NativeEffect::Keyboard {
            app, target, verb, args, deadline, canceled,
        }) if keyboard_name(action) == Some(*verb) =>
        {
            computer::keyboard::execute(
                app, target, verb, args, *deadline, || canceled(), before, recheck
            )
        }
        _ => Err(INVALID),
    }
}

impl<'a> Request<'a, NativeEffect<'a>> {
    /// The existing authenticated queue must provide the current request on
    /// every check; returning another request (even matching labels) refuses.
    pub(crate) fn execute_native<'r>(
        &'r self,
        profile: &ConfigLocation,
        current: &mut dyn FnMut() -> Result<&'r Self, &'static str>,
        started: Check<'_>,
    ) -> Result<Value, &'static str> {
        self.run(profile, current, started, apply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_action_variant_is_required_before_native_effect() {
        let clipboard = json!({"action":"clipboard_read"});
        let effect = NativeEffect::Clipboard(clipboard.as_object().unwrap());
        assert_eq!(
            apply(DesktopAction::ClipboardWrite, &effect,
                &mut || panic!("no commit"), &mut || panic!("no effect")),
            Err(INVALID)
        );
        assert_eq!(pointer_name(DesktopAction::Key), None);
        assert_eq!(keyboard_name(DesktopAction::Scroll), None);
        assert_eq!(pointer_name(DesktopAction::DoubleClick), Some("double_click"));
        assert_eq!(keyboard_name(DesktopAction::Hotkey), Some("hotkey"));
    }
}
