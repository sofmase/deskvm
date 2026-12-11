//! Modifier translation shared by personal Apps Mode and the managed workspace viewer.
use objc2_app_kit::NSEventModifierFlags;

pub(crate) fn modifier_changes(old: usize, flags: usize) -> Vec<(u32, bool)> {
    let mut changes = Vec::new();
    // Device-dependent bits retain left/right identity. Mac Command maps to Linux Ctrl.
    for (bit, code) in [
        (0x02, 42),
        (0x04, 54),
        (0x01, 125),
        (0x2000, 126),
        (0x20, 56),
        (0x40, 100),
        (0x08, 29),
        (0x10, 97),
    ] {
        if (old ^ flags) & bit != 0 {
            changes.push((code, flags & bit != 0));
        }
    }
    if (old ^ flags) & (1 << 16) != 0 {
        changes.extend([(58, true), (58, false)]);
    }
    changes
}

pub(crate) fn sync_modifiers(old: usize, flags: NSEventModifierFlags) -> usize {
    let mut updated = old;
    for (flag, both, left) in [
        (NSEventModifierFlags::Shift, 0x02 | 0x04, 0x02),
        (NSEventModifierFlags::Control, 0x01 | 0x2000, 0x01),
        (NSEventModifierFlags::Option, 0x20 | 0x40, 0x20),
        (NSEventModifierFlags::Command, 0x08 | 0x10, 0x08),
    ] {
        if !flags.contains(flag) {
            updated &= !both;
        } else if updated & both == 0 {
            updated |= left;
        }
    }
    updated
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_preserve_side_and_reconcile_missed_transitions() {
        let held = NSEventModifierFlags::Shift | NSEventModifierFlags::Command;
        assert_eq!(sync_modifiers(0, held), 0x02 | 0x08);
        assert_eq!(sync_modifiers(0x04 | 0x10, held), 0x04 | 0x10);
        assert_eq!(modifier_changes(0, 0x02 | 0x08), [(42, true), (29, true)]);
        assert_eq!(modifier_changes(0x04 | 0x10, 0), [(54, false), (97, false)]);
        assert_eq!(modifier_changes(0, 0x01 | 0x20), [(125, true), (56, true)]);
        assert_eq!(modifier_changes(0, 1 << 16), [(58, true), (58, false)]);
        assert_eq!(
            sync_modifiers((1 << 16) | 0x08, NSEventModifierFlags::empty()),
            1 << 16
        );
        assert!(modifier_changes(0x04, 0x04).is_empty());
    }
}
