//! Native editing of a single control from a retained Observe result. Only
//! the authorized service turn may select the observation and its member.
//! Never accept a control description from public arguments. The caller holds
//! the input lease, and must drain the worker on cancellation or lost reply.
use serde_json::Value;
use std::time::Instant;

const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const STALE_CONTROL: &str = "COMPUTER_INPUT_TARGET_UNVERIFIED";
const UNKNOWN: &str = "COMPUTER_INPUT_OUTCOME_UNKNOWN";
const MAX_TEXT_BYTES: usize = 64 * 1024;

#[derive(PartialEq, Eq, Debug)]
struct Label {
    role: String,
    automation_id: String,
    name: String,
    class_name: String,
}

impl Label {
    fn new(role: &str, id: &str, name: &str, class: &str) -> Self {
        let normalize = |s: &str| s.trim().to_lowercase();
        Self {
            role: normalize(role),
            automation_id: normalize(id),
            name: normalize(name),
            class_name: normalize(class),
        }
    }

    fn retained(row: &Value) -> Result<Self, &'static str> {
        let field = |key: &str, max| {
            row[key]
                .as_str()
                .filter(|s| s.encode_utf16().count() <= max && !s.contains('\0'))
                .ok_or(STALE_CONTROL)
        };
        if field("source", 3)? != "uia"
            || row["enabled"] != true
            || field("targetId", 100)?.trim().is_empty()
        {
            return Err(STALE_CONTROL);
        }
        let label = Self::new(
            field("role", 100)?,
            field("automationId", 300)?,
            field("name", 500)?,
            field("className", 300)?,
        );
        if label.role.is_empty() || (label.automation_id.is_empty() && label.name.is_empty()) {
            return Err(STALE_CONTROL);
        }
        Ok(label)
    }

    // Same identifier-first rule as Find-UiaTargetEntry in the stock owner.
    // Never select by ordinal, approximate name or nearest screen coordinate.
    fn matches(&self, current: &Self) -> bool {
        self.role == current.role
            && if self.automation_id.is_empty() {
                self.name == current.name && self.class_name == current.class_name
            } else {
                self.automation_id == current.automation_id
            }
    }

    fn unique<T>(&self, mut matches: Vec<(Self, T)>) -> Result<(Self, T), &'static str> {
        if !self.automation_id.is_empty() {
            if matches.len() > 1 && !self.class_name.is_empty() {
                matches.retain(|(label, _)| self.class_name == label.class_name);
            }
            if matches.len() > 1 && !self.name.is_empty() {
                matches.retain(|(label, _)| self.name == label.name);
            }
        }
        if matches.len() != 1 {
            return Err(STALE_CONTROL);
        }
        matches.pop().ok_or(STALE_CONTROL)
    }
}

fn check_turn(deadline: Instant, canceled: &impl Fn() -> bool) -> Result<(), &'static str> {
    if canceled() {
        Err("CANCELLED")
    } else if Instant::now() >= deadline {
        Err("COMPUTER_INPUT_TIMEOUT")
    } else {
        Ok(())
    }
}

fn text_length(text: &str) -> Result<usize, &'static str> {
    if text.len() > MAX_TEXT_BYTES || text.contains('\0') {
        return Err(INVALID);
    }
    Ok(text.encode_utf16().count())
}

// A provider may have committed before returning an error. Consume the sole
// operation even on error; post-effect failures must never invite a retry.
fn write_once(
    before_effect: &mut dyn FnMut() -> Result<(), &'static str>,
    write: impl FnOnce() -> Result<(), &'static str>,
    verify: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    before_effect()?;
    let result = write();
    let verified = verify();
    result.and(verified).map_err(|_| UNKNOWN)
}

#[cfg(windows)]
use super::{
    Apartment, CLSCTX_INPROC_SERVER, CUIAutomation8, CoCreateInstance, ELEMENT_LIMIT, Element,
    IUIAutomation, IUIAutomation2, IUIAutomationElement, Interface, OwnedTarget, PhysicalDpi,
    ROLES, UIA_ValuePatternId, WindowIdentity, clean, uia_element,
};
#[cfg(windows)]
use windows::{
    Win32::UI::Accessibility::{IUIAutomationTreeWalker, IUIAutomationValuePattern},
    core::BSTR,
};

#[cfg(windows)]
fn automation() -> Result<IUIAutomation, &'static str> {
    // SAFETY: Microsoft UIA, in the caller's existing MTA, no focus stealing.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
            .map_err(|_| STALE_CONTROL)?;
        let settings = uia.cast::<IUIAutomation2>().map_err(|_| STALE_CONTROL)?;
        settings
            .SetConnectionTimeout(500)
            .map_err(|_| STALE_CONTROL)?;
        settings
            .SetTransactionTimeout(500)
            .map_err(|_| STALE_CONTROL)?;
        settings.SetAutoSetFocus(false).map_err(|_| STALE_CONTROL)?;
        Ok(uia)
    }
}

#[cfg(windows)]
fn neighbor(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    first_child: bool,
) -> Result<Option<IUIAutomationElement>, &'static str> {
    // The projected API maps a successful null child to an error. For input,
    // distinguish end of enumeration from a failed/truncated provider walk:
    // treating a failing walk as complete could hide a second matching row.
    let mut raw = std::ptr::null_mut();
    // SAFETY: the retained COM references live through the call. On success
    // UIA transfers one owned reference for each non-null out parameter.
    unsafe {
        let method = if first_child {
            walker.vtable().GetFirstChildElement
        } else {
            walker.vtable().GetNextSiblingElement
        };
        method(walker.as_raw(), element.as_raw(), &mut raw)
            .ok()
            .map_err(|_| STALE_CONTROL)?;
        Ok((!raw.is_null()).then(|| IUIAutomationElement::from_raw(raw)))
    }
}

#[cfg(windows)]
fn control_label(element: &IUIAutomationElement) -> Result<Option<Label>, &'static str> {
    // SAFETY: caller checked the provider's process/root. Never request Value
    // contents, nor read identifying text from a password or hidden control.
    unsafe {
        if element
            .CurrentIsOffscreen()
            .map_err(|_| STALE_CONTROL)?
            .as_bool()
            || element
                .CurrentIsPassword()
                .map_err(|_| STALE_CONTROL)?
                .as_bool()
        {
            return Ok(None);
        }
        let role = element
            .CurrentControlType()
            .map_err(|_| STALE_CONTROL)?
            .0
            .checked_sub(50000)
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|i| ROLES.get(i))
            .copied()
            .unwrap_or("Custom");
        let name = clean(
            element
                .CurrentName()
                .map_err(|_| STALE_CONTROL)?
                .to_string(),
            500,
        );
        let id = clean(
            element
                .CurrentAutomationId()
                .map_err(|_| STALE_CONTROL)?
                .to_string(),
            300,
        );
        if name.is_empty() && id.is_empty() {
            return Ok(None);
        }
        let class = clean(
            element
                .CurrentClassName()
                .map_err(|_| STALE_CONTROL)?
                .to_string(),
            300,
        );
        Ok(Some(Label::new(role, &id, &name, &class)))
    }
}

#[cfg(windows)]
pub(super) fn resolve_control(
    target: &OwnedTarget<'_>,
    original: &Value,
    max: usize,
    deadline: Instant,
    canceled: &impl Fn() -> bool,
) -> Result<(IUIAutomationElement, Element), &'static str> {
    let requested = Label::retained(original)?;
    if !(1..=ELEMENT_LIMIT).contains(&max) {
        return Err(INVALID);
    }
    check_turn(deadline, canceled)?;
    target.visible_capture_bounds()?;
    let uia = automation()?;
    // SAFETY: resolve only the pinned HWND, never search the desktop.
    let root = unsafe { uia.ElementFromHandle(target.hwnd) }.map_err(|_| STALE_CONTROL)?;
    if !target.element_belongs(&root) {
        return Err(STALE_CONTROL);
    }
    let walker = unsafe { uia.ControlViewWalker() }.map_err(|_| STALE_CONTROL)?;
    let mut parents = std::collections::VecDeque::from([root]);
    let mut matches = Vec::new();
    let mut remaining = max.max(120) * 8;
    while let Some(parent) = parents.pop_front() {
        check_turn(deadline, canceled)?;
        let mut next = neighbor(&walker, &parent, true)?;
        while let Some(node) = next {
            check_turn(deadline, canceled)?;
            remaining = remaining.checked_sub(1).ok_or(STALE_CONTROL)?;
            if target.element_belongs(&node) {
                if let Some(label) = control_label(&node)?
                    && requested.matches(&label)
                {
                    matches.push((label, node.clone()));
                }
                parents.push_back(node.clone());
            }
            next = neighbor(&walker, &node, false)?;
        }
    }
    check_turn(deadline, canceled)?;
    let (selected, node) = requested.unique(matches)?;
    if !target.element_belongs(&node) {
        return Err(STALE_CONTROL);
    }
    let mut current = uia_element(&node, 0).ok_or(STALE_CONTROL)?;
    if !current.enabled
        || selected
            != Label::new(
                current.role,
                &current.automation_id,
                &current.name,
                &current.class_name,
            )
    {
        return Err(STALE_CONTROL);
    }
    current.target_id = original["targetId"]
        .as_str()
        .ok_or(STALE_CONTROL)?
        .to_owned();
    target.verify()?;
    check_turn(deadline, canceled)?;
    Ok((node, current))
}

// HWND-less elements still need a current ControlView ancestry proof. PID
// equality alone does not distinguish two top-level windows in one process.
#[cfg(windows)]
pub(super) fn recheck_control(
    target: &OwnedTarget<'_>,
    element: &IUIAutomationElement,
    current: &Element,
) -> Result<(), &'static str> {
    target.visible_capture_bounds()?;
    if !target.element_belongs(element) {
        return Err(STALE_CONTROL);
    }
    let uia = automation()?;
    // SAFETY: UIA interfaces remain in one apartment. Stop at the pinned root
    // and reject foreign ancestry rather than searching for a replacement.
    unsafe {
        let root = uia
            .ElementFromHandle(target.hwnd)
            .map_err(|_| STALE_CONTROL)?;
        if !target.element_belongs(&root) {
            return Err(STALE_CONTROL);
        }
        let walker = uia.ControlViewWalker().map_err(|_| STALE_CONTROL)?;
        let mut node = element.clone();
        let mut found = false;
        for _ in 0..64 {
            let parent = walker.GetParentElement(&node).map_err(|_| STALE_CONTROL)?;
            if !target.element_belongs(&parent) {
                return Err(STALE_CONTROL);
            }
            if uia
                .CompareElements(&root, &parent)
                .map_err(|_| STALE_CONTROL)?
                .as_bool()
            {
                found = true;
                break;
            }
            node = parent;
        }
        if !found {
            return Err(STALE_CONTROL);
        }
    }
    let refreshed = uia_element(element, 0).ok_or(STALE_CONTROL)?;
    if !refreshed.enabled
        || refreshed.role != current.role
        || refreshed.name != current.name
        || refreshed.automation_id != current.automation_id
        || refreshed.class_name != current.class_name
        || refreshed.geometry.display_id != current.geometry.display_id
        || refreshed.geometry.center_x != current.geometry.center_x
        || refreshed.geometry.center_y != current.geometry.center_y
        || !target.element_belongs(element)
    {
        return Err(STALE_CONTROL);
    }
    target.verify()
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn set_value(
    expected: &WindowIdentity,
    original: &Value,
    max: usize,
    text: &str,
    deadline: Instant,
    canceled: &impl Fn() -> bool,
    before_effect: &mut dyn FnMut() -> Result<(), &'static str>,
    recheck: &mut dyn FnMut() -> Result<(), &'static str>,
) -> Result<Value, &'static str> {
    let length = text_length(text)?;
    let deadline = deadline.min(Instant::now() + std::time::Duration::from_secs(5));
    check_turn(deadline, canceled)?;
    recheck()?;
    let _apartment = Apartment::open()?;
    let _dpi = PhysicalDpi::open()?;
    let target = OwnedTarget::open(expected)?;
    let (node, current) = resolve_control(&target, original, max, deadline, canceled)?;
    let value = BSTR::from(text);
    // SAFETY: the pattern is obtained from this exact authorized element.
    // Never fall back to another control, simulated typing, or the clipboard.
    let pattern =
        unsafe { node.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
            .map_err(|_| "COMPUTER_VALUE_PATTERN_UNAVAILABLE")?;
    recheck()?;
    if unsafe { pattern.CurrentIsReadOnly() }
        .map_err(|_| STALE_CONTROL)?
        .as_bool()
    {
        return Err("COMPUTER_VALUE_READ_ONLY");
    }
    recheck_control(&target, &node, &current)?;
    check_turn(deadline, canceled)?;
    write_once(
        before_effect,
        || {
            check_turn(deadline, canceled)?;
            // SAFETY: live provider, bounded BSTR, same thread, one write.
            unsafe { pattern.SetValue(&value) }.map_err(|_| UNKNOWN)
        },
        || {
            check_turn(deadline, canceled)?;
            target.verify()?;
            recheck()
        },
    )?;
    Ok(serde_json::json!({
        "executed":true,"targetId":current.target_id,"displayId":current.geometry.display_id,
        "x":current.geometry.center_x,"y":current.geometry.center_y,
        "textLength":length,"method":"uia-set-value"
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matching_requires_unique_live_member_not_ordinal() {
        let row = json!({"source":"uia","enabled":true,"targetId":"e7","role":"Edit",
            "automationId":"name","className":"TextBox","name":"Name"});
        let key = Label::retained(&row).unwrap();
        let candidate = |class, name| Label::new("edit", "NAME", name, class);
        assert!(key.matches(&candidate("TextBox", "new name")));
        assert!(!key.matches(&Label::new("button", "name", "Name", "TextBox")));
        assert!(!key.matches(&Label::new("edit", "other", "Name", "TextBox")));
        assert_eq!(
            key.unique(vec![
                (candidate("Other", "Name"), 1),
                (candidate("TextBox", "other"), 2),
                (candidate("TextBox", "Name"), 3)
            ]),
            Ok((candidate("TextBox", "Name"), 3))
        );
        assert_eq!(
            key.unique(vec![
                (candidate("TextBox", "Name"), 1),
                (candidate("TextBox", "Name"), 2)
            ]),
            Err(STALE_CONTROL)
        );
        let name_only = Label::new("edit", "", "Name", "TextBox");
        assert!(name_only.matches(&candidate("TextBox", "Name")));
        assert!(!name_only.matches(&candidate("Other", "Name")));
        for (field, value) in [
            ("enabled", json!(false)),
            ("source", json!("ocr")),
            ("targetId", json!("")),
        ] {
            let mut invalid = row.clone();
            invalid[field] = value;
            assert_eq!(Label::retained(&invalid), Err(STALE_CONTROL));
        }
    }

    #[test]
    fn value_limit_is_utf8_and_result_length_is_utf16() {
        assert_eq!(text_length(""), Ok(0));
        assert_eq!(text_length("a😀"), Ok(3));
        let limit = "😀".repeat(MAX_TEXT_BYTES / 4);
        assert_eq!(text_length(&limit), Ok(MAX_TEXT_BYTES / 2));
        assert_eq!(text_length(&(limit + "a")), Err(INVALID));
        assert_eq!(text_length("a\0b"), Err(INVALID));
        let now = Instant::now();
        assert_eq!(check_turn(now, &|| true), Err("CANCELLED"));
        assert_eq!(check_turn(now, &|| false), Err("COMPUTER_INPUT_TIMEOUT"));
    }

    #[test]
    fn revocation_prevents_write_and_lost_reply_never_retries() {
        use std::cell::Cell;
        let writes = Cell::new(0);
        let starts = Cell::new(0);
        let finish = Cell::new(0);
        let invoke = |allowed: bool, ack: bool, verified: bool| {
            write_once(
                &mut || {
                    starts.set(starts.get() + 1);
                    if allowed { Ok(()) } else { Err("REVOKED") }
                },
                || {
                    writes.set(writes.get() + 1);
                    if ack { Ok(()) } else { Err("NO_RESPONSE") }
                },
                || {
                    finish.set(finish.get() + 1);
                    if verified { Ok(()) } else { Err("STOPPED") }
                },
            )
        };
        assert_eq!(invoke(false, true, true), Err("REVOKED"));
        assert_eq!((starts.get(), writes.get(), finish.get()), (1, 0, 0));
        assert_eq!(invoke(true, false, true), Err(UNKNOWN));
        assert_eq!(invoke(true, true, false), Err(UNKNOWN));
        assert_eq!(invoke(true, true, true), Ok(()));
        assert_eq!((starts.get(), writes.get(), finish.get()), (4, 3, 3));
    }
}
