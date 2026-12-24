//! Activation addresses a single retained UIA or OCR member. There is no
//! alternate HWND, provider retry, or replay after an uncertain native call.

mod mouse;
#[cfg(windows)]
pub(crate) use mouse::execute;

const UNVERIFIED: &str = "COMPUTER_INPUT_TARGET_UNVERIFIED";
const UNKNOWN: &str = "COMPUTER_INPUT_OUTCOME_UNKNOWN";
type Check<'a> = &'a mut dyn FnMut() -> Result<(), &'static str>;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum Pattern {
    Invoke,
    Select,
    Toggle,
    ExpandCollapse,
}

impl Pattern {
    fn method(self) -> &'static str {
        match self {
            Self::Invoke => "uia-invoke",
            Self::Select => "uia-select",
            Self::Toggle => "uia-toggle",
            Self::ExpandCollapse => "uia-expand-collapse",
        }
    }
}

// Only a positive absence of all applicable patterns permits the guarded
// center-click path. An unreadable property or provider failure is not absence.
fn choose(
    role: &str,
    mut available: impl FnMut(Pattern) -> Result<bool, &'static str>,
) -> Result<Option<Pattern>, &'static str> {
    use Pattern::*;
    for candidate in [Invoke, Select, Toggle, ExpandCollapse] {
        if candidate == ExpandCollapse && !role.eq_ignore_ascii_case("combobox") {
            break;
        }
        if available(candidate)? {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

// A potentially blocking host callback is never the last check on the
// target. Repeat local checks after it and before invoking the held object.
fn once<T>(
    recheck: Check<'_>,
    before_effect: Check<'_>,
    mut validate: impl FnMut() -> Result<(), &'static str>,
    effect: impl FnOnce() -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    recheck()?;
    validate()?;
    before_effect()?;
    recheck().and_then(|_| validate()).map_err(|_| UNKNOWN)?;
    let result = effect();
    recheck().map_err(|_| UNKNOWN)?;
    result.map_err(|_| UNKNOWN)
}

#[cfg(windows)]
pub(crate) use native::activate;

#[cfg(windows)]
mod native {
    use super::super::{
        Apartment, ELEMENT_LIMIT, OwnedTarget, Perception, PhysicalDpi, WindowIdentity,
        before_deadline, capture, input, observe_held,
    };
    use super::{Check, Pattern, UNKNOWN, UNVERIFIED, choose, mouse, once};
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};
    use windows::Win32::{
        System::Variant::VT_BOOL,
        UI::Accessibility::{
            ExpandCollapseState_Collapsed, ExpandCollapseState_Expanded,
            ExpandCollapseState_PartiallyExpanded, IUIAutomationElement,
            IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
            IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
            UIA_ExpandCollapsePatternId, UIA_InvokePatternId,
            UIA_IsExpandCollapsePatternAvailablePropertyId, UIA_IsInvokePatternAvailablePropertyId,
            UIA_IsSelectionItemPatternAvailablePropertyId, UIA_IsTogglePatternAvailablePropertyId,
            UIA_SelectionItemPatternId, UIA_TogglePatternId,
        },
    };

    fn pattern(
        element: &IUIAutomationElement,
        role: &str,
    ) -> Result<Option<Pattern>, &'static str> {
        choose(role, |candidate| {
            let id = match candidate {
                Pattern::Invoke => UIA_IsInvokePatternAvailablePropertyId,
                Pattern::Select => UIA_IsSelectionItemPatternAvailablePropertyId,
                Pattern::Toggle => UIA_IsTogglePatternAvailablePropertyId,
                Pattern::ExpandCollapse => UIA_IsExpandCollapsePatternAvailablePropertyId,
            };
            // SAFETY: the element belongs to this apartment. Suppress default
            // values so a missing/wrongly typed answer cannot authorize a click.
            let answer =
                unsafe { element.GetCurrentPropertyValueEx(id, true) }.map_err(|_| UNVERIFIED)?;
            if answer.vt() != VT_BOOL {
                return Err(UNVERIFIED);
            }
            bool::try_from(&answer).map_err(|_| UNVERIFIED)
        })
    }

    enum HeldPattern {
        Invoke(IUIAutomationInvokePattern),
        Select(IUIAutomationSelectionItemPattern),
        Toggle(IUIAutomationTogglePattern),
        ExpandCollapse(IUIAutomationExpandCollapsePattern, bool),
    }

    fn should_expand(pattern: &IUIAutomationExpandCollapsePattern) -> Result<bool, &'static str> {
        // SAFETY: querying the retained, same-apartment combo box pattern.
        let state = unsafe { pattern.CurrentExpandCollapseState() }.map_err(|_| UNVERIFIED)?;
        if state == ExpandCollapseState_Collapsed {
            Ok(true)
        } else if state == ExpandCollapseState_Expanded
            || state == ExpandCollapseState_PartiallyExpanded
        {
            Ok(false)
        } else {
            Err(UNVERIFIED)
        }
    }

    impl HeldPattern {
        fn open(element: &IUIAutomationElement, kind: Pattern) -> Result<Self, &'static str> {
            // SAFETY: the typed interface and matching pattern ID come from
            // the same current, re-admitted UIA element. No action occurs here.
            unsafe {
                match kind {
                    Pattern::Invoke => element
                        .GetCurrentPatternAs(UIA_InvokePatternId)
                        .map(Self::Invoke),
                    Pattern::Select => element
                        .GetCurrentPatternAs(UIA_SelectionItemPatternId)
                        .map(Self::Select),
                    Pattern::Toggle => element
                        .GetCurrentPatternAs(UIA_TogglePatternId)
                        .map(Self::Toggle),
                    Pattern::ExpandCollapse => {
                        let pattern = element
                            .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                            .map_err(|_| UNVERIFIED)?;
                        let expand = should_expand(&pattern)?;
                        return Ok(Self::ExpandCollapse(pattern, expand));
                    }
                }
                .map_err(|_| UNVERIFIED)
            }
        }

        fn execute(&self) -> Result<(), &'static str> {
            // SAFETY: uses one held interface on its owning apartment after
            // the last control/authority check. A failed call is never retried.
            unsafe {
                match self {
                    Self::Invoke(control) => control.Invoke(),
                    Self::Select(control) => control.Select(),
                    Self::Toggle(control) => control.Toggle(),
                    Self::ExpandCollapse(control, true) => control.Expand(),
                    Self::ExpandCollapse(control, false) => control.Collapse(),
                }
                .map_err(|_| UNKNOWN)
            }
        }
    }

    /// The host resolves original from its retained same-session, same-app
    /// observation and authorizes the specific member, never caller geometry.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn activate(
        app: &str,
        identity: &WindowIdentity,
        original: &Value,
        max: usize,
        deadline: Instant,
        canceled: &impl Fn() -> bool,
        before_effect: Check<'_>,
        recheck: Check<'_>,
    ) -> Result<Value, &'static str> {
        if app.trim().is_empty()
            || app.encode_utf16().count() > 240
            || app.chars().any(char::is_control)
            || !(1..=ELEMENT_LIMIT).contains(&max)
            || original["enabled"] != true
        {
            return Err(UNVERIFIED);
        }
        let target_id = original["targetId"]
            .as_str()
            .filter(|id| !id.is_empty() && id.encode_utf16().count() <= 100)
            .ok_or(UNVERIFIED)?;
        let deadline = deadline.min(Instant::now() + Duration::from_secs(8));
        recheck()?;
        before_deadline(deadline, canceled)?;
        let _apartment = Apartment::open()?;
        let _dpi = PhysicalDpi::open()?;
        let target = OwnedTarget::open(identity)?;
        if original["source"] == "ocr" {
            let display = original["displayId"].as_str().ok_or(UNVERIFIED)?;
            recheck()?;
            let fresh = observe_held(
                app,
                &target,
                Some(display),
                Perception::Hybrid,
                max,
                deadline,
                canceled,
                recheck,
            )?;
            let rows = fresh.semantic["elements"].as_array().ok_or(UNVERIFIED)?;
            let (x, y) = mouse::current_ocr(original, rows)?;
            mouse::center(
                app,
                &target,
                &fresh.semantic["capture"],
                display,
                x,
                y,
                deadline,
                canceled,
                before_effect,
                recheck,
                || Ok(()),
            )?;
            return Ok(
                json!({"executed":true,"targetId":target_id,"displayId":display,"x":x,"y":y,"method":"ocr-center-click"}),
            );
        }
        if original["source"] != "uia" {
            return Err(UNVERIFIED);
        }
        let (control, current) =
            input::resolve_control(&target, original, max, deadline, canceled)?;
        if !current.enabled {
            return Err(UNVERIFIED);
        }
        let Some(kind) = pattern(&control, current.role)? else {
            // No supported native action. Revalidate the same control and
            // take a new app-only capture, never an old screenshot center.
            let display = current.geometry.display_id.as_str();
            let (x, y) = (current.geometry.center_x, current.geometry.center_y);
            recheck()?;
            input::recheck_control(&target, &control, &current)?;
            let image = capture::Series::default().sample(&target, deadline, canceled, recheck)?;
            let proof = image.provenance_on(app, &target, Some(display))?;
            drop(image);
            mouse::center(
                app,
                &target,
                &proof,
                display,
                x,
                y,
                deadline,
                canceled,
                before_effect,
                recheck,
                || {
                    input::recheck_control(&target, &control, &current)?;
                    if pattern(&control, current.role)?.is_some() {
                        return Err(UNVERIFIED);
                    }
                    Ok(())
                },
            )?;
            return Ok(
                json!({"executed":true,"targetId":target_id,"displayId":display,"x":x,"y":y,"method":"semantic-center-click"}),
            );
        };
        let held = HeldPattern::open(&control, kind)?;
        let check = || {
            before_deadline(deadline, canceled)?;
            if pattern(&control, current.role)? != Some(kind) {
                return Err(UNVERIFIED);
            }
            if let HeldPattern::ExpandCollapse(combo, expand) = &held {
                if should_expand(combo)? != *expand {
                    return Err(UNVERIFIED);
                }
            }
            input::recheck_control(&target, &control, &current)?;
            before_deadline(deadline, canceled)
        };
        once(recheck, before_effect, check, || held.execute())?;
        before_deadline(deadline, canceled).map_err(|_| UNKNOWN)?;
        Ok(
            json!({"executed":true, "targetId":target_id, "displayId":current.geometry.display_id,
            "x":current.geometry.center_x, "y":current.geometry.center_y, "method":kind.method()}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_first_proven_current_pattern_can_be_called() {
        for (mask, role) in (0..16).flat_map(|mask| [(mask, "Button"), (mask, "ComboBox")]) {
            let found = choose(role, |kind| Ok(mask & (1 << kind as u8) != 0)).unwrap();
            let expected = if mask & 1 != 0 {
                Some("uia-invoke")
            } else if mask & 2 != 0 {
                Some("uia-select")
            } else if mask & 4 != 0 {
                Some("uia-toggle")
            } else if role == "ComboBox" && mask & 8 != 0 {
                Some("uia-expand-collapse")
            } else {
                None
            };
            assert_eq!(found.map(Pattern::method), expected);
        }
        assert_eq!(
            choose("Button", |kind| if kind == Pattern::Invoke {
                Err(UNVERIFIED)
            } else {
                panic!("provider error cannot try another control action")
            }),
            Err(UNVERIFIED)
        );
    }

    #[test]
    fn revoked_or_replaced_control_never_receives_input() {
        let effect = || -> Result<(), &'static str> { panic!("input after revocation") };
        let invalid = Cell::new(false);
        let mut mark = || {
            invalid.set(true);
            Ok(())
        };
        assert_eq!(
            once(
                &mut || Ok(()),
                &mut mark,
                || if invalid.get() {
                    Err(UNVERIFIED)
                } else {
                    Ok(())
                },
                effect
            ),
            Err(UNKNOWN)
        );
        assert_eq!(
            once(&mut || Ok(()), &mut || Err("STOPPED"), || Ok(()), effect),
            Err("STOPPED")
        );
        assert_eq!(
            once(&mut || Err("FOREIGN"), &mut || panic!(), || Ok(()), effect),
            Err("FOREIGN")
        );
    }

    #[test]
    fn one_shot_effect_preserves_lost_reply_uncertainty() {
        for fail in [0, 1, 2] {
            let calls = Cell::new(0);
            let mut starts = 0;
            let result = once(
                &mut || {
                    if fail == 1 && calls.get() > 0 {
                        Err("STALE")
                    } else {
                        Ok(())
                    }
                },
                &mut || {
                    starts += 1;
                    Ok(())
                },
                || Ok(()),
                || {
                    calls.set(calls.get() + 1);
                    if fail == 2 { Err("PROVIDER") } else { Ok(()) }
                },
            );
            assert_eq!((calls.get(), starts), (1, 1));
            assert_eq!(result, if fail == 0 { Ok(()) } else { Err(UNKNOWN) });
        }
    }
}
